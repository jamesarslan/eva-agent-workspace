//! The running Eva as the commands ask her, from a chat and from a Work session alike.

#[cfg(feature = "full")]
use crate::chat::api::{encode, text, ChatApi, Refusal, Stream};
#[cfg(feature = "full")]
use crate::work_cmd::WorkApi;
use eva_tui::{Action, Keys, Message, Press, Screen};
#[cfg(feature = "full")]
use serde_json::Value;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
#[cfg(feature = "full")]
use std::sync::Mutex;
use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "full")]
/// A person at this computer asks, not a page or an agent.
const A_PERSON_HERE: [(&str, &str); 1] = [("X-Eva-Agent", "active")];

#[cfg(feature = "full")]
/// What a Work session speaks with, for the commands that are the same in a chat.
pub(crate) struct Through(pub(crate) Arc<dyn WorkApi>);

#[cfg(feature = "full")]
impl ChatApi for Through {
    fn base_url(&self) -> String {
        self.0.base_url()
    }
    fn send(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), Refusal> {
        self.0.send_here(method, path, headers, body).map_err(|e| Refusal::lost(e.user_message()))
    }
    fn stream(&self, _: &str, _: &[(&str, &str)], _: &Value) -> Result<Stream, Refusal> {
        Err(Refusal::lost("A Work session has no chat to write to.".into()))
    }
}

#[cfg(feature = "full")]
pub(crate) fn call(api: &dyn ChatApi, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    api.call(method, path, &A_PERSON_HERE, body).map_err(|e| e.message)
}

#[cfg(feature = "full")]
/// Where the routes of a chat or a Work session begin.
#[derive(Clone, Debug)]
pub(crate) enum Of {
    /// No conversation, or one that has no message yet.
    Nothing,
    Chat { agent: String, thread: String, model: String, title: Arc<Mutex<String>> },
    Work { id: String, native: bool, title: Arc<Mutex<String>> },
}

#[cfg(feature = "full")]
impl Of {
    pub(crate) fn path(&self, what: &str) -> Option<String> {
        match self {
            Self::Nothing => None,
            Self::Chat { agent, thread, .. } => Some(format!("/api/dots/{}/threads/{}/{what}", encode(agent), encode(thread))),
            Self::Work { id, .. } => Some(format!("/api/local/work-sessions/{}/{what}", encode(id))),
        }
    }
}

/// What Esc does while something is waited for.
enum Esc<'a> {
    Nothing,
    /// The work is told, and ends by itself.
    Tells(&'a AtomicBool),
    /// Nobody waits for it any more.
    Leaves,
}

/// Keep the screen alive until the answer is there. When `queued` is given, submitted messages wait
/// above the input and are returned to be sent next; otherwise they return to the input line.
fn until<K: Keys, W: Write, T>(
    screen: &mut Screen<K, W>,
    status: &str,
    answer: &Receiver<T>,
    esc: &Esc<'_>,
    mut queued: Option<&mut Vec<Message>>,
    mut hotkey: Option<(char, &mut dyn FnMut(&mut Screen<K, W>) -> io::Result<Option<&'static str>>)>,
) -> io::Result<Option<T>> {
    if queued.is_some() {
        screen.invite(&eva_tui::keymap::hint_text(eva_tui::keymap::Hint::Working));
    }
    screen.set_status(status)?;
    let mut typed = Vec::new();
    let mut stopped = false;
    let done = loop {
        match answer.try_recv() {
            Ok(done) => break Some(done),
            Err(TryRecvError::Disconnected) => break None,
            Err(TryRecvError::Empty) => {}
        }
        // Wait inside poll so every typed key draws at once instead of behind a channel sleep.
        let (action, triggered) = match hotkey.as_ref() {
            Some((key, _)) => screen.poll_hotkey(Duration::from_millis(30), true, *key)?,
            None => (screen.poll(Duration::from_millis(30), true)?, false),
        };
        if triggered {
            let next = match hotkey.as_mut() {
                Some((_, on_key)) => on_key(screen)?,
                None => None,
            };
            if let Some(next) = next {
                hotkey = None;
                screen.set_status(next)?;
            }
        }
        match (action, esc) {
            (Some(Action::Submit(message)), _) if !message.is_blank() => {
                if let Some(waiting) = queued.as_deref_mut() {
                    waiting.push(message);
                    screen.zone().waiting = waiting.iter().map(Message::shown).collect();
                    screen.frame()?;
                } else {
                    typed.push(message);
                }
            }
            (Some(Action::Press(Press::TakeBack)), _) => {
                if let Some(msg) = queued.as_deref_mut().and_then(Vec::pop) {
                    screen.zone().waiting = queued.as_deref().map_or_else(Vec::new, |q| q.iter().map(Message::shown).collect());
                    screen.editor().give_back([msg]);
                    screen.frame()?;
                }
            }
            (Some(Action::Escape | Action::Interrupt), Esc::Leaves) => {
                stopped = true;
                break None;
            }
            (Some(Action::Escape | Action::Interrupt), Esc::Tells(stop)) => {
                stopped = true;
                stop.store(true, Ordering::SeqCst);
            }
            _ => {}
        }
        screen.frame()?;
    };
    if let Some(waiting) = queued {
        screen.zone().waiting.clear();
        if stopped && !waiting.is_empty() {
            screen.editor().give_back(waiting.drain(..));
        }
    }
    screen.set_status("")?;
    if !typed.is_empty() {
        screen.editor().give_back(typed);
    }
    Ok(done)
}

/// Do something that takes a moment. `None` when it broke.
pub(crate) fn wait<K: Keys, W: Write, T: Send>(screen: &mut Screen<K, W>, status: &str, work: impl FnOnce() -> T + Send) -> io::Result<Option<T>> {
    let (tell, answer) = channel();
    std::thread::scope(|scope| {
        scope.spawn(move || drop(tell.send(work())));
        until(screen, status, &answer, &Esc::Nothing, None, None)
    })
}

/// Do something that can take long. Esc stops it.
pub(crate) fn wait_and_stop<K: Keys, W: Write, T: Send>(screen: &mut Screen<K, W>, status: &str, work: impl FnOnce(&AtomicBool) -> T + Send) -> io::Result<Option<T>> {
    let (tell, answer) = channel();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = &stop;
        scope.spawn(move || drop(tell.send(work(stop))));
        until(screen, &format!("{status}, Esc stops"), &answer, &Esc::Tells(stop), None, None)
    })
}

/// Like [`wait_and_stop`], with a verbatim status line and one wait-only hotkey on the empty input
/// line. Returning `Some(next)` from `on_key` updates the status line and retires the hotkey.
pub(crate) fn wait_and_stop_with_key<K: Keys, W: Write, T: Send>(
    screen: &mut Screen<K, W>,
    status: &str,
    key: char,
    mut on_key: impl FnMut(&mut Screen<K, W>) -> io::Result<Option<&'static str>>,
    work: impl FnOnce(&AtomicBool) -> T + Send,
) -> io::Result<Option<T>> {
    let (tell, answer) = channel();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stop = &stop;
        scope.spawn(move || drop(tell.send(work(stop))));
        let on_key: &mut dyn FnMut(&mut Screen<K, W>) -> io::Result<Option<&'static str>> = &mut on_key;
        until(screen, status, &answer, &Esc::Tells(stop), None, Some((key, on_key)))
    })
}

/// Like [`wait_and_stop`], while letting submitted messages wait above the input to be sent next.
pub(crate) fn wait_and_stop_queuing<K: Keys, W: Write, T: Send>(
    screen: &mut Screen<K, W>,
    status: &str,
    work: impl FnOnce(&AtomicBool) -> T + Send,
) -> io::Result<(Option<T>, Vec<Message>)> {
    let (tell, answer) = channel();
    let stop = AtomicBool::new(false);
    let mut queued = Vec::new();
    let done = std::thread::scope(|scope| {
        let stop = &stop;
        scope.spawn(move || drop(tell.send(work(stop))));
        until(screen, &format!("{status}, Esc stops"), &answer, &Esc::Tells(stop), Some(&mut queued), None)
    })?;
    Ok((done, queued))
}

/// Wait for something that goes on without this terminal. `None` when the person left it, or when
/// it broke.
pub(crate) fn wait_or_leave<K: Keys, W: Write, T: Send + 'static>(screen: &mut Screen<K, W>, status: &str, work: impl FnOnce() -> T + Send + 'static) -> io::Result<Option<T>> {
    let (tell, answer) = channel();
    std::thread::spawn(move || drop(tell.send(work())));
    until(screen, &format!("{status}, Esc leaves"), &answer, &Esc::Leaves, None, None)
}

#[cfg(feature = "full")]
/// Like [`wait_or_leave`], while letting submitted messages wait above the input to be sent next.
pub(crate) fn wait_or_leave_queuing<K: Keys, W: Write, T: Send + 'static>(
    screen: &mut Screen<K, W>,
    status: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> io::Result<(Option<T>, Vec<Message>)> {
    let (tell, answer) = channel();
    std::thread::spawn(move || drop(tell.send(work())));
    let mut queued = Vec::new();
    let done = until(screen, &format!("{status}, Esc leaves"), &answer, &Esc::Leaves, Some(&mut queued), None)?;
    Ok((done, queued))
}

/// A question beside the work, and the answer when it comes. Dropping it stops the question.
pub(crate) struct Beside {
    answer: Receiver<Result<String, String>>,
    stop: Arc<AtomicBool>,
}

impl Beside {
    /// Where the answer has to be sent, and the sign that nobody waits for it any more.
    pub(crate) fn new() -> (Self, Sender<Result<String, String>>, Arc<AtomicBool>) {
        let (tell, answer) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        (Self { answer, stop: Arc::clone(&stop) }, tell, stop)
    }

    #[cfg(feature = "full")]
    /// Ask the running Eva.
    pub(crate) fn ask(eva: Arc<dyn ChatApi>, path: String, body: Value) -> Self {
        let (beside, tell, _) = Self::new();
        std::thread::spawn(move || {
            let said = call(eva.as_ref(), "POST", &path, Some(&body)).map(|said| text(&said, "answer").to_string());
            // Nobody waits any more after Esc.
            let _ = tell.send(said);
        });
        beside
    }

    /// The answer, when it is there already.
    pub(crate) fn now(&self) -> Option<Result<String, String>> {
        match self.answer.try_recv() {
            Ok(said) => Some(said),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("Your question was not answered.".into())),
        }
    }

    pub(crate) fn wait<K: Keys, W: Write>(self, screen: &mut Screen<K, W>) -> io::Result<Option<Result<String, String>>> {
        until(screen, "Eva thinks about your question, Esc leaves it", &self.answer, &Esc::Leaves, None, None)
    }
}

impl Drop for Beside {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_tui::testing::{key, press, Reader};

    #[test]
    fn what_is_typed_while_eva_looks_stays_in_the_line_and_esc_ends_the_waiting() {
        let enter = press(eva_tui::KeyCode::Enter);
        let (mut screen, _) = Reader::sit((60, 24), vec![("Looking", "later".chars().map(key).collect()), ("later", vec![enter])]);
        let done = wait(&mut screen, "Looking…", || std::thread::sleep(Duration::from_millis(500))).unwrap();
        assert!(done.is_some());
        assert_eq!(screen.editor().text(), "later");

        let esc = vec![press(eva_tui::KeyCode::Esc)];
        let (mut screen, _) = Reader::sit((60, 24), vec![("Esc leaves", esc.clone())]);
        let left = wait_or_leave(&mut screen, "Thinking", || std::thread::sleep(Duration::from_secs(5))).unwrap();
        assert!(left.is_none());
        let (mut screen, _) = Reader::sit((60, 24), vec![("Esc stops", esc)]);
        let told = wait_and_stop(&mut screen, "Writing", |stop| {
            let since = std::time::Instant::now();
            while !stop.load(Ordering::SeqCst) && since.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            stop.load(Ordering::SeqCst)
        });
        assert_eq!(told.unwrap(), Some(true));
    }

    #[test]
    fn queueing_during_a_long_wait_shows_typed_letters_and_queues_submitted_messages() {
        let enter = press(eva_tui::KeyCode::Enter);
        let (done_tx, done_rx) = channel::<()>();
        let (mut screen, paper) = Reader::sit((80, 24), vec![
            ("Eva writes a summary", "next message".chars().map(key).collect()),
            ("next message", vec![enter]),
            ("Then: next message", Vec::new()),
        ]);
        let (result, queued) = wait_and_stop_queuing(&mut screen, "Eva writes a summary", move |_| {
            let _ = done_rx.recv_timeout(Duration::from_millis(600));
            42
        }).unwrap();
        drop(done_tx);
        assert_eq!(result, Some(42));
        assert_eq!(queued.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["next message"]);
        assert!(paper.text().contains("Then: next message"), "{}", paper.text());
    }

    #[test]
    fn wait_and_stop_with_key_fires_once_retires_and_keeps_esc_and_paste() {
        let mut calls = 0usize;
        let (mut screen, paper) = Reader::sit((90, 24), vec![
            ("U show full link", vec![key('u')]),
            ("FULL-LINK-LINE", vec![key('u'), press(eva_tui::KeyCode::Esc)]),
        ]);
        let stopped = wait_and_stop_with_key(
            &mut screen,
            "Finish sign-in in your browser · U show full link · Esc cancel",
            'u',
            |screen| {
                calls += 1;
                screen.say("FULL-LINK-LINE", eva_tui::Paint::dim)?;
                Ok(Some("Finish sign-in in your browser · Esc cancel"))
            },
            |stop| {
                let since = std::time::Instant::now();
                while !stop.load(Ordering::SeqCst) && since.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                stop.load(Ordering::SeqCst)
            },
        )
        .unwrap();
        assert_eq!(stopped, Some(true));
        assert_eq!(calls, 1);
        assert_eq!(screen.editor().text(), "u", "after retiring hotkey, 'u' types normally");
        assert!(paper.text().contains("FULL-LINK-LINE"), "{}", paper.text());

        // Pasting "u" never triggers the hotkey, and Esc still stops.
        let mut pasted_calls = 0usize;
        let (mut screen, _) = Reader::sit((90, 24), vec![
            ("U show full link", vec![eva_tui::Event::Paste("u".into()), press(eva_tui::KeyCode::Esc)]),
        ]);
        let stopped = wait_and_stop_with_key(
            &mut screen,
            "Finish sign-in in your browser · U show full link · Esc cancel",
            'u',
            |_| {
                pasted_calls += 1;
                Ok(Some("Finish sign-in in your browser · Esc cancel"))
            },
            |stop| {
                let since = std::time::Instant::now();
                while !stop.load(Ordering::SeqCst) && since.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                stop.load(Ordering::SeqCst)
            },
        )
        .unwrap();
        assert_eq!(stopped, Some(true));
        assert_eq!(pasted_calls, 0);
        assert_eq!(screen.editor().text(), "u");
    }
}

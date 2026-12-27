//! What turns sound into words.
use std::fmt;
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

/// 16 bit samples of one channel in this many a second. Everything in this library uses them.
pub const RATE: u32 = 16_000;

/// What is known about the speech before it is written down.
#[derive(Clone, Copy, Debug, Default)]
pub struct About<'a> {
    /// Codes such as `en`, as chosen by the person. With one, that is the language. With several,
    /// the engine finds out which of them is spoken. It never answers with one that is not here.
    pub languages: &'a [String],
    /// Names that may be spoken: projects, agents, models, skills.
    pub hints: &'a [String],
    /// The one of `languages` that was heard just before. The engine takes it as it is.
    pub known: Option<&'a str>,
    /// Where the engine says which language it hears, as soon as it is sure. So the next request
    /// knows it, even when somebody stops this one before its words are there.
    pub found: Option<&'a OnceLock<String>>,
    /// Nobody needs the words, only their language. It is empty when the engine is not sure.
    pub only_language: bool,
}

/// What was understood. No words means that nobody spoke.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    pub text: String,
    /// One of the languages that were asked for, or empty when nobody spoke.
    pub language: String,
    /// How long the writing took, without finding out the language.
    pub took: Duration,
}

/// Why there are no words. None of these holds a part of the sound or the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Nothing answers.
    Away,
    /// It took too long.
    Slow,
    /// The engine answered with something that Eva does not understand.
    Unclear,
    /// Nobody waits for the words any more.
    Stopped,
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Trouble::Away => "The speech engine does not answer.",
            Trouble::Slow => "The speech engine took too long.",
            Trouble::Unclear => "The speech engine gave an unclear answer.",
            Trouble::Stopped => "Stopped.",
        })
    }
}

impl std::error::Error for Trouble {}

/// Ends a request from another thread, and its connection with it. A server works on one request
/// after the other and drops one whose connection is gone.
#[derive(Debug, Default)]
pub struct Stop {
    stopped: AtomicBool,
    connection: Mutex<Option<TcpStream>>,
}

impl Stop {
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.close();
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    pub(crate) fn holds(&self, connection: &TcpStream) {
        *self.connection.lock().unwrap_or_else(PoisonError::into_inner) = connection.try_clone().ok();
        if self.is_stopped() {
            self.close();
        }
    }

    fn close(&self) {
        if let Some(connection) = self.connection.lock().unwrap_or_else(PoisonError::into_inner).take() {
            let _ = connection.shutdown(Shutdown::Both);
        }
    }
}

/// A speech engine. It takes a whole piece of sound and gives its words.
pub trait Engine: Send + Sync {
    fn hear(&self, sound: &[i16], about: About<'_>, stop: &Stop) -> Result<Heard, Trouble>;
}

//! Answers like the server of whisper.cpp, as far as Eva asks: `/health` and `/inference`. Nothing is
//! printed, and neither sound nor words go into a file.
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use eva_voice::engine::RATE;
use eva_voice::languages::ALL;
use eva_voice::serve::{answer, form, is_gone, request};
use eva_voice::sound::read_wav;
use serde_json::{json, Value};

/// Why a piece of sound has no words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Nobody waits for them any more.
    Gone,
    /// The model does not know the language.
    Language,
    Failed,
}

pub trait Hears: Send {
    /// The words of this sound. `gone` says whether anybody still waits for them.
    fn hear(&mut self, sound: &[i16], language: &str, gone: &dyn Fn() -> bool) -> Result<String, Why>;
}

/// The other side sends at once what it has.
const PATIENCE: Duration = Duration::from_secs(20);

/// Answer below this path until `over` is set and one more connection comes.
pub fn serve(listener: &TcpListener, path: &str, ear: &mut dyn Hears, over: &AtomicBool) {
    let ear = Mutex::new(ear);
    thread::scope(|scope| {
        for connection in listener.incoming().flatten() {
            if over.load(Ordering::SeqCst) {
                return;
            }
            let ear = &ear;
            scope.spawn(move || one(connection, path, ear));
        }
    });
}

/// End [`serve`] from another thread.
pub fn end(over: &AtomicBool, at: SocketAddr) {
    over.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(at);
}

fn one(mut connection: TcpStream, path: &str, ear: &Mutex<&mut dyn Hears>) {
    let _ = connection.set_read_timeout(Some(PATIENCE));
    let _ = connection.set_write_timeout(Some(PATIENCE));
    let Some((asked, body)) = request(&mut connection) else { return };
    let said = match asked.strip_prefix(path) {
        Some("/health") => Ok(json!({ "status": "ok" })),
        Some("/inference") => match words(&connection, &body, ear) {
            Err(Why::Gone) => return,
            said => said,
        },
        _ => return answer(&mut connection, 404, &json!({ "error": "There is nothing here." })),
    };
    match said {
        Ok(said) => answer(&mut connection, 200, &said),
        Err(Why::Language) => answer(&mut connection, 400, &json!({ "error": "The model does not know this language." })),
        Err(_) => answer(&mut connection, 500, &json!({ "error": "The model could not do it." })),
    }
}

fn words(connection: &TcpStream, body: &[u8], ear: &Mutex<&mut dyn Hears>) -> Result<Value, Why> {
    let (fields, file) = form(body);
    let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
    // The model has to be told the language. It cannot find out.
    if field("detect_language") == Some("true") {
        return Err(Why::Language);
    }
    let (code, name) = ALL.iter().find(|(code, _)| Some(*code) == field("language")).ok_or(Why::Language)?;
    let sound = read_wav(&file).map_err(|_| Why::Failed)?;
    let mut ear = ear.lock().unwrap_or_else(PoisonError::into_inner);
    if is_gone(connection) {
        return Err(Why::Gone);
    }
    let text = ear.hear(&sound, code, &|| is_gone(connection))?;
    // It listens to all of the sound, so the words end where the sound does.
    let end = sound.len() as f64 / f64::from(RATE);
    let parts = if text.trim().is_empty() { json!([]) } else { json!([{ "id": 0, "text": text, "start": 0.0, "end": end }]) };
    Ok(json!({ "language": name.to_lowercase(), "text": text, "segments": parts }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use eva_voice::engine::{About, Engine, Stop, Trouble};
    use eva_voice::whisper::Whisper;

    use super::*;

    /// Says how much sound it got, and in which language. Of long sound it hears nothing until
    /// nobody waits any more.
    struct Counts;

    impl Hears for Counts {
        fn hear(&mut self, sound: &[i16], language: &str, gone: &dyn Fn() -> bool) -> Result<String, Why> {
            let until = Instant::now() + Duration::from_secs(30);
            while sound.len() > RATE as usize * 10 {
                assert!(Instant::now() < until, "nobody told that the other side is gone");
                if gone() {
                    return Err(Why::Gone);
                }
                thread::sleep(Duration::from_millis(1));
            }
            match (language, sound.len()) {
                ("sv", _) => Err(Why::Language),
                (_, 0) => Ok(" ".into()),
                (_, 1) => Err(Why::Failed),
                (_, length) => Ok(format!(" {length} {language}")),
            }
        }
    }

    fn running(test: impl FnOnce(&str)) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (at, over) = (listener.local_addr().unwrap(), AtomicBool::new(false));
        thread::scope(|scope| {
            scope.spawn(|| serve(&listener, "/secret", &mut Counts, &over));
            test(&format!("http://{at}/secret"));
            end(&over, at);
        });
    }

    fn hear(url: &str, length: usize, language: &str, stop: &Stop) -> Result<String, Trouble> {
        Whisper::new(url).hear(&vec![0; length], About { languages: &[language.into()], ..About::default() }, stop).map(|heard| heard.text)
    }

    #[test]
    fn eva_asks_it_like_a_whisper_server_and_nobody_else_finds_it() {
        running(|url| {
            let whisper = Whisper::new(url);
            assert!(whisper.answers(PATIENCE));
            assert!(!Whisper::new(url.strip_suffix("/secret").unwrap()).answers(PATIENCE), "the path is the key");
            assert_eq!(hear(url, 1600, "en", &Stop::default()), Ok("1600 en".into()));
            assert_eq!(hear(url, 0, "en", &Stop::default()), Ok(String::new()));
            assert_eq!(hear(url, 1, "en", &Stop::default()), Err(Trouble::Unclear));
            assert_eq!(hear(url, 1600, "sv", &Stop::default()), Err(Trouble::Unclear));
            let several = ["en".to_string(), "de".to_string()];
            let found = whisper.hear(&[0; 1600], About { languages: &several, ..About::default() }, &Stop::default());
            assert_eq!(found.map(|heard| heard.text), Err(Trouble::Unclear), "it does not guess a language");
        });
    }

    #[test]
    fn it_stops_when_nobody_waits_and_takes_the_next() {
        running(|url| {
            let stop = Arc::new(Stop::default());
            let other = Arc::clone(&stop);
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                other.stop();
            });
            assert_eq!(hear(url, RATE as usize * 11, "en", &stop), Err(Trouble::Stopped));
            assert_eq!(hear(url, 1600, "en", &Stop::default()), Ok("1600 en".into()));
        });
    }
}

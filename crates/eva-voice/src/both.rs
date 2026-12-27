//! Two engines as one: the better one for English, and whisper for every other language.
use std::sync::atomic::{AtomicBool, Ordering};

use crate::engine::{About, Engine, Heard, Stop, Trouble};
use crate::languages::for_whisper;
use crate::spell::{goes_round, once};
use crate::whisper::Whisper;

/// Gives a server, once it answers. It is asked only when its server is needed, so that nobody loads
/// a model for a language that is not spoken.
pub type Ready = Box<dyn Fn(&Stop) -> Result<Whisper, Trouble> + Send + Sync>;

pub fn is_english(code: &str) -> bool {
    for_whisper(code) == Some("en")
}

/// The engine for English cannot find out which language it hears, and it takes no names. So with
/// several languages whisper says which one is spoken, and English goes to the other one.
pub struct Both {
    english: Ready,
    other: Ready,
    /// The one for English does not start here. Nobody waits for it again.
    broken: AtomicBool,
}

impl Both {
    pub fn new(english: Ready, other: Ready) -> Self {
        Self { english, other, broken: AtomicBool::new(false) }
    }

    /// The same, once the servers that the first words need are up. With `only_english` whisper stays
    /// off. Otherwise it is the first that is needed, and the other one gets ready in the meantime.
    pub fn warm(english: Ready, other: Ready, only_english: bool, stop: &Stop) -> Result<Self, Trouble> {
        let both = Self::new(english, other);
        std::thread::scope(|scope| {
            let whisper = scope.spawn(|| if only_english { Ok(()) } else { (both.other)(stop).map(drop) });
            let english = both.english(stop).map(drop);
            match (english, whisper.join().unwrap_or(Err(Trouble::Away))) {
                (Err(Trouble::Stopped), _) | (_, Err(Trouble::Stopped)) => Err(Trouble::Stopped),
                // Each of them is asked again when it is needed.
                _ => Ok(()),
            }
        })?;
        Ok(both)
    }

    fn english(&self, stop: &Stop) -> Result<Whisper, Trouble> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(Trouble::Away);
        }
        (self.english)(stop).inspect_err(|trouble| self.broken.store(*trouble != Trouble::Stopped, Ordering::SeqCst))
    }

    /// Which language is spoken. When whisper is not here, English is the only one that can be written.
    fn which<'a>(&self, sound: &[i16], about: About<'a>, stop: &Stop) -> Result<&'a str, Trouble> {
        match (self.other)(stop).and_then(|whisper| whisper.which(sound, about, stop)) {
            Err(Trouble::Away) => about.languages.iter().find(|code| is_english(code)).map(String::as_str).ok_or(Trouble::Away),
            found => found,
        }
    }
}

impl Engine for Both {
    fn hear(&self, sound: &[i16], about: About<'_>, stop: &Stop) -> Result<Heard, Trouble> {
        if about.only_language {
            return match (self.other)(stop).and_then(|whisper| whisper.hear(sound, about, stop)) {
                // Then English is the only one that can be written.
                Err(Trouble::Away) => Ok(Heard::default()),
                heard => heard,
            };
        }
        let language = match (about.languages, about.known) {
            ([one], _) => one,
            (_, Some(known)) => known,
            (_, None) => self.which(sound, about, stop)?,
        };
        let about = About { known: Some(language), ..about };
        let by_whisper = || (self.other)(stop)?.hear(sound, about, stop);
        if !is_english(language) {
            return by_whisper();
        }
        match self.english(stop).and_then(|engine| engine.hear(sound, about, stop)) {
            Ok(heard) if !goes_round(&heard.text) => Ok(heard),
            Err(Trouble::Stopped) => Err(Trouble::Stopped),
            // Whisper is the second try, when it is here.
            heard => by_whisper().or_else(|trouble| match heard {
                _ if trouble == Trouble::Stopped => Err(trouble),
                Ok(heard) => Ok(Heard { text: once(&heard.text), ..heard }),
                Err(first) => Err(first),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use super::*;
    use crate::engine::RATE;
    use crate::fake::Server;

    struct Try {
        english: Server,
        other: Server,
        /// How often each of them was needed.
        needed: Arc<[AtomicUsize; 2]>,
    }

    impl Try {
        fn new() -> Self {
            Self { english: Server::start(), other: Server::start(), needed: Arc::default() }
        }

        fn hear(&self, languages: &[&str], known: Option<&str>) -> Result<(String, String), Trouble> {
            let ready = |whisper: Whisper, which: usize| -> Ready {
                let needed = Arc::clone(&self.needed);
                Box::new(move |_| {
                    needed[which].fetch_add(1, Ordering::SeqCst);
                    Ok(whisper.clone())
                })
            };
            let both = Both::new(ready(Whisper::other(&self.english.url()), 0), ready(Whisper::new(&self.other.url()), 1));
            let languages: Vec<String> = languages.iter().map(|one| one.to_string()).collect();
            let sound: Vec<i16> = (0..RATE as i32 * 2).map(|n| if n % 40 < 20 { 6000 } else { -6000 }).collect();
            both.hear(&sound, About { languages: &languages, known, ..About::default() }, &Stop::default()).map(|heard| (heard.text, heard.language))
        }

        /// Requests to the English one and to the other one.
        fn asked(&self) -> (usize, usize) {
            (self.english.asked().len(), self.other.asked().len())
        }
    }

    fn said(language: &str) -> Result<(String, String), Trouble> {
        Ok(("one two three four five".into(), language.into()))
    }

    #[test]
    fn english_goes_to_its_own_engine_and_the_rest_to_whisper() {
        let t = Try::new();
        assert_eq!(t.hear(&["en"], None), said("en"));
        assert_eq!((t.asked(), t.needed[1].load(Ordering::SeqCst)), ((1, 0), 0), "whisper is not even started");
        assert_eq!(t.hear(&["sv"], None), said("sv"));
        assert_eq!((t.asked(), t.needed[0].load(Ordering::SeqCst)), ((1, 1), 1));
        // With several languages whisper finds out which one it is.
        assert_eq!(t.hear(&["sv", "en"], None), said("en"));
        assert_eq!(t.asked(), (2, 2));
        t.other.speaks("swedish");
        assert_eq!(t.hear(&["en", "sv"], None), said("sv"));
        assert_eq!(t.asked(), (2, 4));
        // What is known is not asked for again.
        assert_eq!(t.hear(&["en", "sv"], Some("en")), said("en"));
        assert_eq!(t.asked(), (3, 4));
    }

    #[test]
    fn whisper_is_the_second_try_for_english() {
        let t = Try::new();
        t.english.away(true);
        assert_eq!(t.hear(&["en"], None), said("en"));
        t.english.away(false);
        t.english.says(&"bulk ".repeat(40));
        assert_eq!(t.hear(&["en"], None), said("en"), "it went round in circles");
        t.other.away(true);
        assert_eq!(t.hear(&["en"], None), Ok(("bulk".into(), "en".into())), "better than nothing");
        assert_eq!(t.hear(&["sv", "en"], None), Ok(("bulk".into(), "en".into())), "and nobody can say which language it is");
        assert_eq!(t.hear(&["sv", "tr"], None), Err(Trouble::Away));
        t.english.away(true);
        assert_eq!(t.hear(&["en"], None), Err(Trouble::Away));
    }

    #[test]
    fn an_engine_that_does_not_start_is_tried_once() {
        let (server, tries) = (Server::start(), Arc::new(AtomicUsize::new(0)));
        let (whisper, counted) = (Whisper::new(&server.url()), Arc::clone(&tries));
        let english: Ready = Box::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(Trouble::Away)
        });
        let both = Both::new(english, Box::new(move |_| Ok(whisper.clone())));
        for _ in 0..3 {
            let heard = both.hear(&[6000; RATE as usize], About { languages: &["en".into()], ..About::default() }, &Stop::default());
            assert!(!heard.unwrap().text.is_empty());
        }
        assert_eq!(tries.load(Ordering::SeqCst), 1);
    }
}

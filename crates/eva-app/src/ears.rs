//! The speech engine of macOS 26 and newer, as far as it needs no Mac: what its messages mean, which
//! of its two listeners writes a language down, and what a page hears of a take or a download.
//! `mac/ears.swift` is the engine and `mac/ears.rs` the way to it.
use crate::voice::{Fetch, Tells, Why};

/// One message of the engine. The kinds have the same numbers in `mac/ears.swift`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// Words that may still change.
    Live(String),
    /// Words that stay. They come after the ones before, with their own spaces.
    Stays(String),
    Over,
    Failed(String),
    /// From now on it listens.
    Ready,
    /// The language is not on this Mac.
    Missing,
    /// How much of a language is there, in hundredths.
    Progress(u8),
    Languages(Languages),
    /// The app says this itself when nothing was heard for too long.
    Late,
}

impl Said {
    pub fn read(kind: i32, text: &str) -> Option<Self> {
        Some(match kind {
            0 => Self::Live(text.into()),
            1 => Self::Stays(text.into()),
            2 => Self::Over,
            3 => Self::Failed(text.into()),
            4 => Self::Ready,
            5 => Self::Missing,
            6 => Self::Progress((text.parse::<f64>().ok()?.clamp(0.0, 1.0) * 100.0) as u8),
            7 => Self::Languages(Languages::read(text)),
            _ => return None,
        })
    }

    /// Nothing comes after it.
    pub fn is_last(&self) -> bool {
        matches!(self, Self::Over | Self::Failed(_) | Self::Missing)
    }
}

// ---------------------------------------------------------------------------
// Languages
// ---------------------------------------------------------------------------

/// What the two listeners of macOS can write down, and what of it is on this Mac. The newer one makes
/// fewer mistakes, dictation knows more languages.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Languages {
    newer: Known,
    dictation: Known,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Known {
    can: Vec<String>,
    here: Vec<String>,
}

/// A language with its place, such as `sv-SE`, and who writes it down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub language: String,
    pub dictation: bool,
}

impl Languages {
    fn read(text: &str) -> Self {
        // One entry of macOS is for several languages of India at once, and nobody can choose that.
        let mut lines = text.lines().map(|line| line.split(' ').filter(|one| !one.is_empty() && !one.starts_with("mul")).map(str::to_owned).collect());
        let mut next = || lines.next().unwrap_or_default();
        Self { newer: Known { can: next(), here: next() }, dictation: Known { can: next(), here: next() } }
    }

    /// macOS has the engine, but it does nothing on this Mac.
    pub fn is_empty(&self) -> bool {
        self.newer.can.is_empty() && self.dictation.can.is_empty()
    }

    /// The ones that this Mac writes down now.
    pub fn ready(&self) -> Vec<String> {
        sorted(self.newer.here.iter().chain(&self.dictation.here))
    }

    /// The ones that macOS can get. One that is here in another place, such as `en-AU`, is not among them.
    pub fn can_fetch(&self) -> Vec<String> {
        let ready = self.ready();
        let is_here = |language: &str| ready.iter().any(|one| base(one) == base(language));
        sorted(self.newer.can.iter().chain(&self.dictation.can).filter(|one| !is_here(one)))
    }

    /// Who writes `language` down now. `system` are the languages of this Mac.
    pub fn listener(&self, language: &str, system: &[String]) -> Option<Listener> {
        choose(language, system, &self.newer.here, &self.dictation.here)
    }

    /// Who would write `language` down after a download.
    pub fn to_fetch(&self, language: &str, system: &[String]) -> Option<Listener> {
        choose(language, system, &self.newer.can, &self.dictation.can)
    }
}

fn sorted<'a>(all: impl Iterator<Item = &'a String>) -> Vec<String> {
    let mut all: Vec<_> = all.cloned().collect();
    all.sort();
    all.dedup();
    all
}

fn choose(language: &str, system: &[String], newer: &[String], dictation: &[String]) -> Option<Listener> {
    [(newer, false), (dictation, true)].into_iter()
        .find_map(|(all, dictation)| Some(Listener { language: with_place(language, system, all)?, dictation }))
}

/// A page says `en`, and macOS wants a place with it: the one that was asked for, the one of this Mac,
/// the usual one, or any.
fn with_place(language: &str, system: &[String], all: &[String]) -> Option<String> {
    let base = base(language);
    let fits = |one: &&String| self::base(one) == base;
    let usual = if base == "en" { "en-US".into() } else { format!("{base}-{}", base.to_uppercase()) };
    let own = system.iter().filter(fits).cloned();
    std::iter::once(language.to_owned()).chain(own).chain([usual])
        .find_map(|wanted| all.iter().find(|one| **one == wanted))
        .or_else(|| all.iter().find(fits)).cloned()
}

/// `sv` of `sv-SE`. Some languages have two names, as in `voice-ears.js`.
fn base(language: &str) -> String {
    let base = language.split(['-', '_']).next().unwrap_or_default().to_lowercase();
    match base.as_str() {
        "nb" => "no".into(),
        "iw" => "he".into(),
        "fil" => "tl".into(),
        _ => base,
    }
}

// ---------------------------------------------------------------------------
// What a page hears
// ---------------------------------------------------------------------------

/// One take. What comes after its end is not told.
pub struct Hearing {
    take: String,
    stays: String,
    state: State,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Opens,
    Listens,
    Over,
}

impl Hearing {
    pub fn new(take: &str) -> Self {
        Self { take: take.into(), stays: String::new(), state: State::Opens }
    }

    pub fn hears(&mut self, said: &Said) -> Option<Tells> {
        let take = self.take.clone();
        match (self.state, said) {
            (State::Over, _) => None,
            (State::Opens, Said::Ready) => {
                self.state = State::Listens;
                Some(Tells::Started { take })
            }
            (State::Opens, Said::Late) => self.trouble(Why::Away),
            (_, Said::Failed(_)) => self.trouble(Why::Away),
            (_, Said::Missing) => self.trouble(Why::Language),
            (_, Said::Live(text)) => Some(self.words(text, false)),
            (_, Said::Stays(text)) => {
                self.stays.push_str(text);
                Some(self.words("", false))
            }
            (_, Said::Over) => {
                self.state = State::Over;
                Some(self.words("", true))
            }
            (_, Said::Ready | Said::Late | Said::Progress(_) | Said::Languages(_)) => None,
        }
    }

    fn words(&self, live: &str, last: bool) -> Tells {
        Tells::Words { take: self.take.clone(), committed: self.stays.trim().into(), live: live.trim().into(), last }
    }

    fn trouble(&mut self, why: Why) -> Option<Tells> {
        self.state = State::Over;
        Some(Tells::Trouble { take: self.take.clone(), why })
    }
}

/// The download of one language. `language` is the word of the page for it.
pub struct Fetching {
    language: String,
    percent: u8,
    over: bool,
}

impl Fetching {
    /// Begin, and what to tell about it.
    pub fn new(language: &str) -> (Self, Tells) {
        let begun = Self { language: language.into(), percent: 0, over: false };
        let tells = begun.now();
        (begun, tells)
    }

    /// How far it is, for a page that did not hear the beginning.
    pub fn now(&self) -> Tells {
        self.is(Fetch::Running)
    }

    pub fn hears(&mut self, said: &Said) -> Option<Tells> {
        let state = match said {
            _ if self.over => return None,
            Said::Progress(percent) if *percent != self.percent => {
                self.percent = *percent;
                Fetch::Running
            }
            Said::Over => Fetch::Ready,
            Said::Failed(_) | Said::Missing => Fetch::Failed,
            _ => return None,
        };
        self.over = state != Fetch::Running;
        Some(self.is(state))
    }

    /// The person does not want it any more.
    pub fn stop(&mut self) -> Option<Tells> {
        let stops = !std::mem::replace(&mut self.over, true);
        stops.then(|| self.is(Fetch::Stopped))
    }

    fn is(&self, state: Fetch) -> Tells {
        Tells::Fetch { language: self.language.clone(), state, percent: self.percent }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lists of a Mac with English alone.
    const LISTS: &str = "de-AT de-CH de-DE en-AU en-GB en-US mul-IN zh-CN zh-TW\nen-AU en-GB en-US\nde-DE en-GB en-US nb-NO pt-BR pt-PT sv-SE tr-TR\nen-GB en-US";

    fn all(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn each_kind_of_message_is_read_and_a_newer_one_is_left_out() {
        for (kind, text, wanted) in [
            (0, "open the", Said::Live("open the".into())),
            (1, "Open the demo.", Said::Stays("Open the demo.".into())),
            (2, "", Said::Over),
            (3, "gone", Said::Failed("gone".into())),
            (4, "", Said::Ready),
            (5, "", Said::Missing),
            (6, "0.429", Said::Progress(42)),
            (6, "7", Said::Progress(100)),
        ] {
            assert_eq!(Said::read(kind, text), Some(wanted), "{kind}");
        }
        assert_eq!((Said::read(6, "much"), Said::read(8, "")), (None, None));
        let Some(Said::Languages(known)) = Said::read(7, LISTS) else { panic!("no languages") };
        assert_eq!(known.ready(), ["en-AU", "en-GB", "en-US"]);
        assert_eq!(known.can_fetch(), ["de-AT", "de-CH", "de-DE", "nb-NO", "pt-BR", "pt-PT", "sv-SE", "tr-TR", "zh-CN", "zh-TW"]);
        assert!(!known.is_empty() && Languages::read("\n\n\n").is_empty());
    }

    #[test]
    fn a_language_gets_a_place_and_the_newer_listener_comes_first() {
        let known = Languages::read(LISTS);
        let system = all(&["en-SE", "sv-SE", "de-CH"]);
        for (language, here, fetched) in [
            ("en", "en-US", "en-US"),
            ("en-GB", "en-GB", "en-GB"),
            ("de", "", "de-CH"),
            ("zh", "", "zh-CN"),
            ("sv", "", "sv-SE by dictation"),
            ("no", "", "nb-NO by dictation"),
            ("pt", "", "pt-PT by dictation"),
            ("so", "", ""),
            ("", "", ""),
        ] {
            let name = |one: Option<Listener>| one.map(|one| one.language + if one.dictation { " by dictation" } else { "" }).unwrap_or_default();
            assert_eq!(name(known.listener(language, &system)), here, "{language} now");
            assert_eq!(name(known.to_fetch(language, &system)), fetched, "{language} after a download");
        }
        assert_eq!(known.listener("en", &all(&["en-GB"])).unwrap().language, "en-GB", "the English of this Mac");
        assert_eq!(known.to_fetch("de", &[]).unwrap().language, "de-DE", "the usual German");
    }

    fn words(committed: &str, live: &str, last: bool) -> Option<Tells> {
        Some(Tells::Words { take: "a1".into(), committed: committed.into(), live: live.into(), last })
    }

    #[test]
    fn words_that_may_change_become_words_that_stay_and_late_ones_are_not_told() {
        let mut hearing = Hearing::new("a1");
        for (said, told) in [
            (Said::Ready, Some(Tells::Started { take: "a1".into() })),
            (Said::Ready, None),
            (Said::Live("open".into()), words("", "open", false)),
            (Said::Live(" Open the".into()), words("", "Open the", false)),
            (Said::Stays("Open the demo.".into()), words("Open the demo.", "", false)),
            (Said::Late, None),
            (Said::Live(" run".into()), words("Open the demo.", "run", false)),
            (Said::Stays(" Run it.".into()), words("Open the demo. Run it.", "", false)),
            (Said::Over, words("Open the demo. Run it.", "", true)),
            (Said::Over, None),
            (Said::Stays(" Late.".into()), None),
            (Said::Failed("late".into()), None),
        ] {
            assert_eq!(hearing.hears(&said), told, "{said:?}");
        }
    }

    #[test]
    fn a_take_that_does_not_open_says_why() {
        for (said, why) in [(Said::Missing, Why::Language), (Said::Failed("gone".into()), Why::Away), (Said::Late, Why::Away)] {
            let mut hearing = Hearing::new("a1");
            assert_eq!(hearing.hears(&said), Some(Tells::Trouble { take: "a1".into(), why }));
            assert_eq!(hearing.hears(&Said::Ready), None, "it is over");
        }
        // Nobody spoke.
        assert_eq!(Hearing::new("a1").hears(&Said::Over), words("", "", true));
    }

    #[test]
    fn a_download_is_told_once_for_each_step_and_ends_once() {
        let is = |state, percent| Tells::Fetch { language: "sv".into(), state, percent };
        let (mut one, begun) = Fetching::new("sv");
        assert_eq!(begun, is(Fetch::Running, 0));
        assert_eq!(one.hears(&Said::Progress(0)), None);
        assert_eq!(one.hears(&Said::Progress(40)), Some(is(Fetch::Running, 40)));
        assert_eq!((one.hears(&Said::Progress(40)), one.now()), (None, is(Fetch::Running, 40)));
        assert_eq!(one.hears(&Said::Over), Some(is(Fetch::Ready, 40)));
        assert_eq!((one.stop(), one.hears(&Said::Progress(50))), (None, None));

        // macOS refuses, or it is not there afterwards.
        for said in [Said::Failed("offline".into()), Said::Missing] {
            let (mut one, _) = Fetching::new("sv");
            assert_eq!((one.hears(&said), one.hears(&Said::Over)), (Some(is(Fetch::Failed, 0)), None));
        }
        let (mut one, _) = Fetching::new("sv");
        one.hears(&Said::Progress(12));
        assert_eq!((one.stop(), one.stop(), one.hears(&Said::Over)), (Some(is(Fetch::Stopped, 12)), None, None));
    }
}

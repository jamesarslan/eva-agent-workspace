//! One recording that becomes words while it comes in. This part only decides what is written down
//! next. It starts nothing and waits for nothing: whoever owns the take asks for the next [`Job`],
//! has an engine do it, and hands back the result.
use std::fmt;
use std::time::{Duration, Instant};

use crate::engine::{Heard, Trouble, RATE};
use crate::languages::space;
use crate::level::{frames, loudness, quietest, speaks, Room, FRAME};
use crate::sound;
use crate::wire::{Progress, SECONDS};

/// Sound that comes in between two looks at the words that may still change.
const NEW: usize = frames(700);
/// So much quiet after speech is a sign that the person may be done. A look at everything begins at
/// once then, and often its words are already the text when the button is pressed.
const DONE: usize = frames(240);
/// A click, down and up, is not longer than this. Every word is.
const CLICK: usize = frames(100);
/// The most that such a look covers.
const LOOK: usize = frames(12_000);
/// A pause ends a piece.
const PAUSE: usize = frames(600);
/// The least sound before a pause that makes a piece, for a quick engine and for a slow one. Shorter
/// pieces cost words: of 1,394 words with pauses in them 136 were wrong after cuts from 5 seconds on, and
/// 82 after cuts from 10 or from 20 on.
const QUICK: usize = frames(10_000);
const SLOW: usize = frames(20_000);
/// The longest piece. Whisper listens to 30 seconds at a time.
const LONGEST: usize = frames(28_000);
/// Without a pause a piece ends at the quietest place of its last seconds.
const TAIL: usize = frames(3_000);
/// Speech begins softly, so a little of the quiet before it stays.
const BEFORE: usize = frames(300);
/// Quiet that nobody needs is dropped from here on.
const QUIET: usize = frames(5_000);
/// The language found in less sound than this is found again.
const SURE: usize = frames(3_000);
/// The least sound in which the language can be found for a take of a few seconds.
const ENOUGH: usize = frames(1_500);
/// An engine that is this quick may look for the language more often.
const AT_ONCE: Duration = Duration::from_millis(300);
/// So much sound decides the language of a piece. Whisper is sometimes wrong about a few seconds that
/// begin softly, and the engine for English makes nonsense of a sentence in Swedish.
const DECIDED: usize = frames(6_000);
/// So much speech between two pauses may be in a language of its own. People change it after a pause.
const PART: usize = frames(2_000);
/// While somebody goes on, whisper is asked for it after so much of a part. After 2.3 seconds it was
/// wrong or not sure about 10 of 29 parts in Swedish and Turkish, after this about one.
const GOES_ON: usize = frames(4_000);
/// So much of the quiet after a part goes with it. With twice as much whisper heard Icelandic in a
/// Turkish sentence.
const AFTER: usize = frames(200);
/// An engine that needs longer every time is not asked for the language of each part.
const PATIENT: Duration = Duration::from_millis(2_500);
/// An engine that answers within this time keeps up with speech.
const KEEPS_UP: Duration = Duration::from_secs(1);
/// After a failed try.
const AGAIN: Duration = Duration::from_secs(2);

/// Why sound was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotTaken {
    /// Half a sample.
    BadSound,
    /// Sound before it is missing, from this byte on.
    Gap(u64),
    TooLong,
    /// The person has stopped speaking already.
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// The words of this sound stay, and the sound goes.
    Stays,
    /// Words to look at while the person speaks.
    Look,
    /// The same for the first part of a long piece. Later looks begin after it.
    Held,
    /// Only the language of the speech between two pauses.
    Part,
}

/// Sound to write down.
pub struct Job {
    pub sound: Vec<i16>,
    known: Option<String>,
    kind: Kind,
    /// The frames of the take's sound where this one begins and ends.
    from: usize,
    to: usize,
}

impl Job {
    /// The end of the take does not wait for it.
    pub fn may_be_stopped(&self) -> bool {
        matches!(self.kind, Kind::Look | Kind::Held)
    }

    /// Nobody needs its words.
    pub fn only_language(&self) -> bool {
        self.kind == Kind::Part
    }

    /// The language that is known already.
    pub fn known(&self) -> Option<&str> {
        self.known.as_deref()
    }
}

/// How the words come.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// The engine may show words while the person speaks, when it keeps up.
    pub live: bool,
    /// How long the quickest request of the take before this one took.
    pub before: Option<Duration>,
    /// Finding the language is a request of its own. It is done early, so that the end need not wait
    /// for it.
    pub find: bool,
}

pub struct Take {
    live: bool,
    find: bool,
    /// The last two requests.
    took: [Option<Duration>; 2],
    quickest: Option<Duration>,
    /// Bytes that came in.
    got: u64,
    /// Sound whose words are not written down for good, and its loudness.
    sound: Vec<i16>,
    levels: Vec<u16>,
    room: Room,
    text: String,
    /// Letters in each language.
    spoken: Vec<(String, usize)>,
    /// Words of the sound that is still here: the frames that are held, their words, and all of them.
    held: (usize, String),
    look: String,
    /// The frame up to which somebody looked.
    looked: usize,
    /// The frame up to which a look goes that is on its way, and what the last one heard. Only for
    /// looks at all the sound that is here.
    looks: Option<usize>,
    whole: Option<(usize, Heard)>,
    known: Option<String>,
    /// The language that was found in so many frames of this piece, when they are too few to be sure.
    likely: Option<(String, usize)>,
    /// The language of the piece before this one. A few words more are in the same one.
    before: Option<String>,
    /// Where the part between two pauses begins whose language was asked for last, and that language.
    /// It is empty when nobody could tell.
    part: (usize, Option<String>),
    /// Here the person changed the language, so the piece ends, and it is in this one.
    change: Option<(usize, String)>,
    /// Somebody looked for the language of this piece already.
    tried: bool,
    not_before: Option<Instant>,
    ended: bool,
    failed: Option<Trouble>,
}

/// Sound and words are the person's. They are never printed.
impl fmt::Debug for Take {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Take").field("ms", &self.ms()).finish_non_exhaustive()
    }
}

impl Take {
    pub fn new(pace: Pace) -> Self {
        Self {
            live: pace.live, find: pace.find, took: [pace.before, None], quickest: None, got: 0, sound: Vec::new(), levels: Vec::new(),
            room: Room::default(), text: String::new(), spoken: Vec::new(), held: (0, String::new()), look: String::new(), looked: 0,
            looks: None, whole: None, known: None, likely: None, before: None, part: (0, None), change: None, tried: false, not_before: None, ended: false, failed: None,
        }
    }

    /// Take in the bytes that begin at this place. What came before is skipped, so a piece may come
    /// twice.
    pub fn sound(&mut self, from: u64, bytes: &[u8]) -> Result<(), NotTaken> {
        if !from.is_multiple_of(2) || !bytes.len().is_multiple_of(2) {
            return Err(NotTaken::BadSound);
        }
        if self.ended {
            return Err(NotTaken::Ended);
        }
        if from > self.got {
            return Err(NotTaken::Gap(self.got));
        }
        let known = usize::try_from(self.got - from).unwrap_or(usize::MAX).min(bytes.len());
        let new = sound::samples(&bytes[known..]).ok_or(NotTaken::BadSound)?;
        if self.got + (new.len() * 2) as u64 > u64::from(SECONDS * RATE * 2) {
            return Err(NotTaken::TooLong);
        }
        self.got += (new.len() * 2) as u64;
        self.sound.extend(new);
        for frame in self.sound[self.levels.len() * FRAME..].chunks_exact(FRAME) {
            let level = loudness(frame);
            self.levels.push(level);
            self.room.hear(level);
        }
        Ok(())
    }

    /// No more sound comes. After trouble this tries once more. True when the look that is on its
    /// way covers all the speech, so that its words are the text.
    pub fn end(&mut self) -> bool {
        self.ended = true;
        self.failed = None;
        self.not_before = None;
        self.looks.is_some_and(|to| self.has_all(to))
    }

    /// After this frame, and a little before it, nobody spoke.
    fn quiet_since(&self, frame: usize) -> bool {
        !speaks(&self.levels[frame.saturating_sub(BEFORE)..], self.room.limit())
    }

    /// A look until this frame has every word. People get softer at the end of a sentence, so a faint
    /// sound counts here too: to write everything down once more costs a second, and a word that is
    /// missing is worse. Only the button that ends the take may click.
    fn has_all(&self, frame: usize) -> bool {
        let faint = self.room.limit() / 2;
        self.quiet_since(frame) && self.levels[frame..].iter().filter(|level| **level > faint).count() <= CLICK
    }

    /// What to write down now. One job at a time.
    pub fn next(&mut self, now: Instant) -> Option<Job> {
        if self.failed.is_some() || self.not_before.is_some_and(|then| now < then) {
            return None;
        }
        let limit = self.room.limit();
        let loud = |at: &usize| self.levels[*at] > limit;
        let Some(first) = (0..self.levels.len()).find(loud).filter(|_| speaks(&self.levels, limit)) else {
            let keep = if self.ended { 0 } else { BEFORE };
            if self.ended || self.levels.len() > QUIET {
                self.drop_until(self.levels.len().saturating_sub(keep));
            }
            return None;
        };
        if let Some((at, _)) = self.change {
            // When the room became louder since, the words before it may count as quiet now.
            let from = if first < at { first.saturating_sub(BEFORE) } else { 0 };
            return Some(self.job(Kind::Stays, from, at));
        }
        if let Some((from, to)) = self.part(limit) {
            return Some(self.job(Kind::Part, from, to));
        }
        let whole = if self.ended { self.whole.take() } else { None };
        let right = |heard: &Heard| self.known.as_ref().is_none_or(|known| *known == heard.language);
        if let Some((_, heard)) = whole.filter(|(to, heard)| self.has_all(*to) && right(heard)) {
            self.keep(heard);
            self.drop_until(self.levels.len());
            return None;
        }
        let from = first.saturating_sub(BEFORE);
        if let Some(to) = self.piece(from, limit) {
            return Some(self.job(Kind::Stays, from, to));
        }
        let from = from.max(self.held.0);
        let seen = self.looked.max(from);
        let finds = self.find && !self.tried && self.levels.len() - from >= SURE;
        if !(self.live && self.keeps_up() || finds) || self.quiet_since(seen) || self.levels.len() - seen < self.enough(limit) {
            return None;
        }
        self.tried |= finds;
        if self.levels.len() - from <= LOOK {
            self.looks = (self.held.0 == 0).then_some(self.levels.len());
            return Some(self.job(Kind::Look, from, self.levels.len()));
        }
        Some(self.job(Kind::Held, from, quietest(&self.levels, from + LOOK - TAIL, from + LOOK)))
    }

    /// The speech between two pauses whose language is asked for next. The first part of a take needs no
    /// question as long as it is the only one, because the looks find its language.
    fn part(&self, limit: u16) -> Option<(usize, usize)> {
        // A computer that is only busy now asks too, because a sentence in the wrong language is lost.
        let patient = self.quickest.or(self.took[0]).is_none_or(|took| took < PATIENT);
        if !self.find || !patient {
            return None;
        }
        let all = self.levels.len();
        let (mut from, mut spoken, mut quiet) = (self.part.0, 0, 0);
        let mut parts = Vec::new();
        for at in from..=all {
            if at < all && self.levels[at] > limit {
                if spoken == 0 {
                    from = from.max(at.saturating_sub(BEFORE));
                }
                (spoken, quiet) = (spoken + 1, 0);
                continue;
            }
            // A few words belong to the ones after them.
            let over = if at == all { self.ended || all - from >= GOES_ON } else { quiet + 1 == PAUSE };
            if spoken >= PART && over {
                parts.push((from, (at - quiet + AFTER).min(all)));
                spoken = 0;
            }
            quiet += 1;
        }
        match (&self.part.1, parts.as_slice()) {
            // Then the end waits for one question less.
            (None, [first, ..]) if self.before.is_some() || parts.len() > 1 || spoken > CLICK => Some(*first),
            (Some(_), [_, next, ..]) => Some(*next),
            _ => None,
        }
    }

    /// The language of one part. When it is another one than before, a piece ends there: an engine
    /// writes down one language at a time, and the one for English leaves out everything else.
    fn spoke(&mut self, from: usize, language: String) {
        let before = self.part.1.take();
        if language.is_empty() {
            // Nobody can tell, so it counts as the one before.
            self.part = (from, before.or(Some(language)));
            return;
        }
        match before {
            Some(before) if before.is_empty() => {}
            Some(before) if before != language => self.change = Some((from, before)),
            _ => self.known = Some(language.clone()),
        }
        self.part = (from, Some(language));
    }

    /// How much new sound a look waits for.
    fn enough(&self, limit: u16) -> usize {
        if self.levels.iter().rev().take(DONE).all(|level| *level <= limit) {
            return 0;
        }
        // The language found in less would be looked for once more at the end.
        let asks = self.find && self.known.is_none() && self.likely.is_none() && self.before.is_none();
        let slow = self.took.iter().flatten().min().is_none_or(|took| *took > AT_ONCE);
        if asks && slow { ENOUGH } else { NEW }
    }

    /// Where the words that stay end, when there is enough for them.
    fn piece(&self, from: usize, limit: u16) -> Option<usize> {
        let (all, room) = (self.levels.len(), from + LONGEST);
        if self.ended && all <= room {
            return Some(all);
        }
        let least = if self.ended { PAUSE } else if self.live && self.keeps_up() { QUICK } else { SLOW };
        let (mut quiet, mut last) = (0, None);
        for at in from..all.min(room) {
            quiet = if self.levels[at] > limit { 0 } else { quiet + 1 };
            // In the middle of the pause, so that both sides keep some of it.
            if quiet >= PAUSE && at + 1 - quiet >= from + least {
                last = Some(at + 1 - quiet + PAUSE / 2);
            }
        }
        last.or_else(|| (all >= room).then(|| quietest(&self.levels, room - TAIL, room)))
    }

    fn job(&self, kind: Kind, from: usize, to: usize) -> Job {
        // The last frame of all may be a part of one.
        let end = if self.ended && to == self.levels.len() { self.sound.len() } else { to * FRAME };
        let few = to - from < SURE;
        let likely = self.likely.as_ref().filter(|(_, heard)| few || self.ended && to - from <= heard * 2);
        let change = self.change.as_ref().map(|(_, language)| language);
        let known = change.or(self.known.as_ref()).or(self.before.as_ref().filter(|_| few)).or(likely.map(|(language, _)| language));
        Job { sound: self.sound[from * FRAME..end].to_vec(), known: known.cloned(), kind, from, to }
    }

    fn keeps_up(&self) -> bool {
        // One slow answer of a busy computer is no reason to stop.
        self.took.iter().flatten().min().is_none_or(|took| *took < KEEPS_UP)
    }

    /// The engine is sure of the language of a job. This comes before its result.
    pub fn found(&mut self, job: &Job, language: &str) {
        let (heard, other) = (job.sound.len() / FRAME, self.before.as_ref().is_some_and(|before| before != language));
        if job.kind != Kind::Stays && heard >= if other { DECIDED } else { ENOUGH } {
            self.likely = Some((language.into(), heard));
        }
    }

    /// The result of a job.
    pub fn done(&mut self, job: Job, heard: Result<Heard, Trouble>, now: Instant) {
        if job.kind == Kind::Part {
            match heard {
                Ok(heard) => self.spoke(job.from, heard.language),
                Err(Trouble::Stopped) => {}
                // The words matter more than their language.
                Err(_) => self.find = false,
            }
            return;
        }
        let whole = self.looks.take().is_some();
        let heard = match heard {
            Ok(heard) => heard,
            Err(Trouble::Stopped) => return,
            Err(trouble) if self.ended && job.kind == Kind::Stays => {
                self.failed = Some(trouble);
                return;
            }
            Err(_) if self.ended => return,
            Err(_) => {
                self.not_before = Some(now + AGAIN);
                return;
            }
        };
        self.not_before = None;
        self.took = [Some(heard.took), self.took[0]];
        self.quickest = Some(self.quickest.map_or(heard.took, |other| other.min(heard.took)));
        if job.kind == Kind::Stays {
            let changed = self.change.is_some();
            self.keep(heard);
            self.drop_until(job.to);
            if changed {
                self.known = self.part.1.clone();
            }
            return;
        }
        // An engine without live words is asked once only.
        let same = self.before.as_ref().is_none_or(|before| *before == heard.language);
        if job.sound.len() >= if same && !self.live { SURE } else { DECIDED } * FRAME && !heard.text.is_empty() {
            self.known = Some(heard.language.clone());
        }
        // Two looks that do not agree say nothing. The end looks for the language in all of the sound.
        if self.likely.as_ref().is_some_and(|(language, _)| *language != heard.language) {
            self.likely = None;
        }
        self.looked = job.to;
        if self.live {
            self.look = self.held.1.clone();
            add(&mut self.look, &heard);
        }
        if job.kind == Kind::Held {
            self.held = (job.to, self.look.clone());
        }
        self.whole = whole.then_some((job.to, heard));
    }

    /// These words stay.
    fn keep(&mut self, heard: Heard) {
        add(&mut self.text, &heard);
        if !heard.text.is_empty() {
            let letters = heard.text.chars().count();
            match self.spoken.iter_mut().find(|(language, _)| *language == heard.language) {
                Some((_, all)) => *all += letters,
                None => self.spoken.push((heard.language.clone(), letters)),
            }
            self.before = Some(heard.language);
        }
    }

    fn drop_until(&mut self, frame: usize) {
        let all = frame == self.levels.len() && self.ended;
        self.sound.drain(..if all { self.sound.len() } else { frame * FRAME });
        self.levels.drain(..frame);
        self.held = (0, String::new());
        self.look.clear();
        self.looked = 0;
        self.whole = None;
        self.known = None;
        self.likely = None;
        self.change = None;
        self.part = if self.part.0 < frame { (0, None) } else { (self.part.0 - frame, self.part.1.take()) };
        self.tried = false;
    }

    pub fn progress(&self) -> Progress {
        Progress { next: self.got, committed: self.text.clone(), live: self.look.clone() }
    }

    /// The whole text and its main language, once nothing is left to write down.
    pub fn said(&self) -> Option<Result<(String, String), Trouble>> {
        if let Some(trouble) = self.failed {
            return Some(Err(trouble));
        }
        let main = self.spoken.iter().max_by_key(|(_, letters)| *letters).map_or(String::new(), |(language, _)| language.clone());
        (self.ended && self.sound.is_empty()).then(|| Ok((self.text.clone(), main)))
    }

    pub fn has_ended(&self) -> bool {
        self.ended
    }

    /// The length of the sound that came in.
    pub fn ms(&self) -> u64 {
        self.got * 1000 / u64::from(RATE * 2)
    }

    /// How long the quickest request took, for the next take.
    pub fn quickest(&self) -> Option<Duration> {
        self.quickest
    }
}

fn add(text: &mut String, heard: &Heard) {
    if !text.is_empty() && !heard.text.is_empty() {
        text.push_str(space(&heard.language));
    }
    text.push_str(&heard.text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{About, Engine, Stop};
    use crate::fake::FakeEngine;
    use std::sync::OnceLock;

    fn tone(ms: usize) -> Vec<u8> {
        sound::bytes(&(0..ms * 16).map(|n| if n % 40 < 20 { 6000 } else { -6000 }).collect::<Vec<i16>>())
    }

    fn quiet(ms: usize) -> Vec<u8> {
        vec![0; ms * 32]
    }

    /// A person who speaks, and an engine that needs so long for each request.
    struct Try {
        take: Take,
        now: Instant,
        each: Duration,
        engine: FakeEngine,
        /// The kind of each request and the milliseconds of its sound.
        jobs: Vec<(Kind, usize)>,
        lives: Vec<String>,
    }

    impl Try {
        fn new(each_ms: u64) -> Self {
            let take = Take::new(Pace { live: true, before: None, find: false });
            Self { take, now: Instant::now(), each: Duration::from_millis(each_ms), engine: FakeEngine::default(), jobs: Vec::new(), lives: Vec::new() }
        }

        /// One job, when there is one.
        fn work(&mut self) -> bool {
            let Some(job) = self.take.next(self.now) else { return false };
            self.jobs.push((job.kind, job.sound.len() / 16));
            let found = OnceLock::new();
            let about = About { languages: &["en".into(), "sv".into()], hints: &[], known: job.known(), found: Some(&found), only_language: job.only_language() };
            let heard = self.engine.hear(&job.sound, about, &Stop::default());
            self.now += self.each;
            if let Some(language) = found.get() {
                self.take.found(&job, language);
            }
            self.take.done(job, heard.map(|heard| Heard { took: self.each, ..heard }), self.now);
            true
        }

        /// The sound comes in pieces of 300 ms.
        fn speak(&mut self, sound: &[u8]) -> &mut Self {
            for piece in sound.chunks(9_600) {
                self.take.sound(self.take.got, piece).unwrap();
                self.work();
                let live = self.take.progress().live;
                if self.lives.last() != Some(&live) {
                    self.lives.push(live);
                }
            }
            self
        }

        fn end(&mut self) -> Result<String, Trouble> {
            self.take.end();
            while self.work() {}
            self.take.said().expect("nothing is left").map(|(text, _)| text)
        }

        fn stays(&self) -> Vec<usize> {
            self.jobs.iter().filter(|(kind, _)| *kind == Kind::Stays).map(|(_, ms)| *ms).collect()
        }
    }

    #[test]
    fn words_come_while_the_person_speaks_and_the_end_replaces_them() {
        let mut t = Try::new(300);
        t.speak(&quiet(600)).speak(&tone(2000));
        assert_eq!(t.lives, ["", "one", "one two three"]);
        assert_eq!(t.take.progress().committed, "");
        assert_eq!(t.end().unwrap(), "one two three four five");
        assert_eq!(t.stays(), [2300], "the quiet before the speech is not sent");
        assert_eq!(t.take.said().unwrap().unwrap().1, "en");
    }

    #[test]
    fn a_look_at_everything_is_the_text() {
        let mut t = Try::new(300);
        t.speak(&tone(2000)).speak(&quiet(900)).speak(&tone(100));
        assert_eq!(t.end().unwrap(), "one two three four five");
        assert_eq!(t.stays(), [0; 0], "nobody spoke after the last look");
        assert_eq!(t.take.said().unwrap().unwrap().1, "en");
        // The same while the look is on its way.
        for (more, all) in [(quiet(600), true), (tone(600), false)] {
            let mut t = Try::new(300);
            t.take.sound(0, &[tone(2000), quiet(500)].concat()).unwrap();
            let job = t.take.next(t.now).unwrap();
            t.take.sound(80_000, &more).unwrap();
            assert_eq!(t.take.end(), all);
            t.take.done(job, Err(Trouble::Away), t.now);
            assert_eq!(t.end().unwrap().split(' ').count(), if all { 5 } else { 6 }, "a look that failed is no loss");
        }
    }

    #[test]
    fn a_pause_makes_words_that_stay_and_their_sound_goes() {
        let mut t = Try::new(300);
        t.speak(&tone(2000)).speak(&quiet(900));
        assert_eq!(t.take.progress().committed, "", "two seconds are too few");
        // People stop to think in the middle of a sentence. An engine that hears only half of it
        // understands it worse.
        t.speak(&tone(4000)).speak(&quiet(900));
        assert_eq!(t.take.progress().committed, "", "and so are eight");
        t.speak(&tone(4000)).speak(&quiet(900));
        assert_eq!(t.take.progress().committed.split(' ').count(), 25);
        assert_eq!(t.take.progress().live, "");
        assert!(t.take.sound.len() < 16 * 1000);
        assert_eq!(t.speak(&tone(800)).end().unwrap().split(' ').count(), 27);
    }

    #[test]
    fn a_slow_engine_gets_long_pieces_and_shows_nothing_before() {
        let mut t = Try::new(2600);
        for _ in 0..8 {
            t.speak(&tone(3200)).speak(&quiet(800));
        }
        let looks = t.jobs.iter().filter(|(kind, _)| *kind != Kind::Stays).count();
        assert_eq!(looks, 1, "one look shows that it does not keep up");
        assert_eq!(t.stays().len(), 1);
        assert!((20_000..28_000).contains(&t.stays()[0]), "{:?}", t.stays());
        assert_eq!(t.end().unwrap().split(' ').count(), 64);
    }

    #[test]
    fn one_slow_answer_does_not_end_the_words() {
        let mut t = Try::new(300);
        t.speak(&tone(900));
        t.each = Duration::from_millis(1500);
        t.speak(&tone(900));
        t.each = Duration::from_millis(300);
        let before = t.jobs.len();
        assert!(t.speak(&tone(1500)).jobs.len() > before);
    }

    #[test]
    fn without_a_pause_a_piece_ends_at_a_quiet_place_and_looks_stay_short() {
        let mut t = Try::new(300);
        // A breath of 200 ms each four seconds is no pause.
        for _ in 0..10 {
            t.speak(&tone(3800)).speak(&quiet(200));
        }
        assert_eq!(t.stays().len(), 1);
        assert!((25_000..=28_000).contains(&t.stays()[0]), "{:?}", t.stays());
        assert!(t.jobs.iter().all(|(kind, ms)| *kind == Kind::Stays || *ms <= 12_000), "{:?}", t.jobs);
        assert!(t.lives.iter().any(|live| live.split(' ').count() > 50), "the words before the look stay on the screen");
        let words = t.end().unwrap().split(' ').count();
        assert!((93..=95).contains(&words), "no word is cut: {words}");
    }

    #[test]
    fn the_language_is_found_in_enough_sound_and_again_for_each_piece() {
        let mut t = Try::new(300);
        t.speak(&tone(1200));
        assert_eq!(t.take.known, None);
        t.speak(&tone(2700));
        assert_eq!(t.take.known, None, "four seconds do not decide about ten");
        t.speak(&tone(3000));
        assert_eq!(t.take.known.as_deref(), Some("en"));
        t.speak(&tone(3500)).speak(&quiet(900));
        assert_eq!((t.stays().len(), t.take.known.as_deref()), (1, None), "the next piece may be in another language");
        t.speak(&tone(4000)).take.end();
        assert_eq!(t.take.next(t.now).unwrap().known(), Some("en"), "nobody has to find it twice");
    }

    #[test]
    fn a_pause_is_looked_at_at_once_and_its_words_are_the_text() {
        let mut t = Try::new(300);
        t.speak(&tone(1500)).speak(&quiet(300));
        assert_eq!(t.jobs.last(), Some(&(Kind::Look, 1800)), "{:?}", t.jobs);
        let looks = t.jobs.len();
        t.speak(&quiet(2400));
        assert_eq!(t.jobs.len(), looks, "nobody said anything more");
        assert_eq!(t.end().unwrap(), "one two three");
        assert_eq!(t.jobs.len(), looks, "the text was there already");
    }

    #[test]
    fn a_soft_word_after_a_pause_is_not_lost() {
        // Softer than speech in this room, and shorter than a word that starts a look.
        for soft in [10, 40] {
            let last: Vec<i16> = (0..200 * 16).map(|n| if n % 40 < 20 { soft } else { -soft }).collect();
            let mut t = Try::new(300);
            t.speak(&tone(1500)).speak(&quiet(300)).speak(&sound::bytes(&last));
            let looks = t.jobs.len();
            t.end().unwrap();
            assert_eq!(t.jobs[looks..], [(Kind::Stays, 2000)], "loudness {soft}: everything is written down again");
        }
        // The click of the button is no word.
        let mut t = Try::new(300);
        t.speak(&tone(1500)).speak(&quiet(300)).speak(&tone(40));
        let looks = t.jobs.len();
        assert_eq!(t.end().unwrap(), "one two three");
        assert_eq!(t.jobs.len(), looks);
    }

    #[test]
    fn a_short_take_looks_for_its_language_once() {
        for (each, first) in [(700, 1500), (100, 900)] {
            let mut t = Try::new(each);
            t.take = Take::new(Pace { live: true, before: Some(t.each), find: true });
            t.speak(&tone(2700));
            assert_eq!(t.jobs[0], (Kind::Look, first), "a quick engine need not wait");
            assert_eq!(t.take.known, None);
            t.take.end();
            assert_eq!(t.take.next(t.now).unwrap().known(), Some("en"), "the end asks for the words only");
        }
        // Two seconds do not decide about ten.
        let mut t = Try::new(700);
        t.take = Take::new(Pace { live: true, before: None, find: true });
        t.take.likely = Some(("en".into(), frames(2_000)));
        t.take.sound(0, &tone(10_000)).unwrap();
        t.take.end();
        assert_eq!(t.take.next(t.now).unwrap().known(), None);
        // A look that somebody stopped has found it too, unless it is a surprise.
        for (before, found) in [("en", Some("en")), ("sv", None)] {
            let mut t = Try::new(700);
            t.take.before = Some(before.into());
            t.take.found(&Job { sound: vec![0; 2_000 * 16], known: None, kind: Kind::Look, from: 0, to: 0 }, "en");
            assert_eq!(t.take.likely.as_ref().map(|(language, _)| language.as_str()), found);
        }
    }

    #[test]
    fn a_language_that_was_wrong_at_first_is_corrected() {
        let mut t = Try::new(300);
        let mut look = |ms: usize, language: &str, sure: bool| {
            let job = Job { sound: vec![0; ms * 16], known: None, kind: Kind::Look, from: 0, to: 0 };
            if sure {
                t.take.found(&job, language);
            }
            t.take.done(job, Ok(Heard { text: "Hej.".into(), language: language.into(), took: Duration::ZERO }), t.now);
            (t.take.known.clone(), t.take.likely.clone().map(|(language, _)| language))
        };
        let (en, sv) = (Some("en".to_string()), Some("sv".to_string()));
        assert_eq!(look(3_200, "en", true), (None, en));
        assert_eq!(look(4_000, "sv", false), (None, None), "the end has to look for it again");
        assert_eq!(look(5_000, "sv", true), (None, sv.clone()));
        assert_eq!(look(6_000, "sv", true), (sv.clone(), sv));
    }

    #[test]
    fn a_change_of_language_needs_more_sound() {
        let mut t = Try::new(300);
        t.speak(&tone(10_400)).speak(&quiet(900)).speak(&tone(1500));
        assert_eq!(t.stays().len(), 1);
        let few = t.take.job(Kind::Look, 0, frames(1500));
        assert_eq!(few.known(), Some("en"), "a few words are in the language of the words before");
        let mut hear = |ms: usize| {
            let job = Job { sound: vec![0; ms * 16], known: None, kind: Kind::Look, from: 0, to: 0 };
            let heard = Heard { text: "Hej.".into(), language: "sv".into(), took: Duration::ZERO };
            t.take.done(job, Ok(heard), t.now);
            t.take.known.clone()
        };
        assert_eq!((hear(4000), hear(6000).as_deref()), (None, Some("sv")));
    }

    /// Softer sound is in the second language for the fake engine.
    fn soft(ms: usize) -> Vec<u8> {
        sound::bytes(&(0..ms * 16).map(|n| if n % 40 < 20 { 3000 } else { -3000 }).collect::<Vec<i16>>())
    }

    #[test]
    fn another_language_after_a_pause_is_a_piece_of_its_own() {
        let take = |each: u64, find: bool, parts: &[&[u8]]| {
            let mut t = Try::new(each);
            t.take = Take::new(Pace { live: true, before: None, find });
            for part in parts {
                t.speak(part);
            }
            let words = t.end().unwrap().split(' ').count();
            let asked = t.jobs.iter().filter(|(kind, _)| *kind == Kind::Part).count();
            let letters: Vec<_> = t.take.spoken.iter().map(|(language, _)| language.clone()).collect();
            (words, asked, t.stays().len(), letters)
        };
        let (first, second) = (["en".to_string()], ["en".to_string(), "sv".to_string()]);
        let pause = quiet(900);
        // Both sentences are short, and the button comes right after the second one.
        assert_eq!(take(150, true, &[&tone(3200), &pause, &soft(2400)]), (14, 2, 2, second.to_vec()));
        // And back again, with a breath at the end.
        assert_eq!(take(150, true, &[&tone(3200), &pause, &soft(2400), &pause, &tone(2800), &quiet(400)]), (21, 3, 3, second.to_vec()));
        // After a piece that ended by itself.
        assert_eq!(take(150, true, &[&tone(10_400), &pause, &soft(2400)]), (32, 1, 2, second.to_vec()));
        // The same language makes one piece, and a few words are in the language of the words before.
        assert_eq!(take(150, true, &[&tone(3200), &pause, &tone(2400), &quiet(400)]), (14, 2, 0, first.to_vec()));
        assert_eq!(take(150, true, &[&tone(3200), &pause, &soft(1200), &quiet(400)]), (11, 1, 0, first.to_vec()));
        // Nobody asks about a part before there is enough of it to be sure.
        let mut t = Try::new(150);
        t.take = Take::new(Pace { live: true, before: None, find: true });
        t.speak(&tone(3200)).speak(&pause).speak(&soft(5400));
        let asked: Vec<usize> = t.jobs.iter().filter(|(kind, _)| *kind == Kind::Part).map(|(_, ms)| *ms).collect();
        assert!(matches!(asked[..], [first, second] if first < 3600 && (4000..4400).contains(&second)), "{asked:?}");
        // A computer that became busy.
        let mut t = Try::new(150);
        t.take = Take::new(Pace { live: true, before: None, find: true });
        t.speak(&tone(3200)).speak(&pause);
        t.each = Duration::from_millis(1500);
        t.speak(&soft(2400));
        assert_eq!((t.end().unwrap().split(' ').count(), t.take.spoken.len()), (14, 2));
        // Nobody asks for one language, and an engine that is never quick is not asked.
        assert_eq!(take(150, false, &[&tone(3200), &pause, &soft(2400), &quiet(400)]).1, 0);
        assert_eq!(take(2600, true, &[&tone(3200), &pause, &soft(2400), &quiet(400)]).1, 0);
    }

    #[test]
    fn a_room_that_gets_louder_after_a_change_of_language_loses_no_words() {
        let tone = |ms: usize, loud: i16| sound::bytes(&(0..ms * 16).map(|n| if n % 40 < 20 { loud } else { -loud }).collect::<Vec<i16>>());
        let mut t = Try::new(150);
        t.take = Take::new(Pace { live: true, before: None, find: true });
        t.speak(&tone(3000, 500)).speak(&quiet(900));
        t.take.change = Some((frames(3300), "sv".into()));
        // While whisper was asked, a machine began to hum, and the first sentence is softer than that.
        t.take.sound(t.take.got, &tone(9000, 1500)).unwrap();
        assert!(t.take.room.limit() > 500, "{}", t.take.room.limit());
        let job = t.take.next(t.now).unwrap();
        assert_eq!((job.kind, job.from, job.to, job.known()), (Kind::Stays, 0, frames(3300), Some("sv")));
    }

    #[test]
    fn an_engine_without_live_words_finds_the_language_early_and_once() {
        let mut t = Try::new(2600);
        t.take = Take::new(Pace { live: false, before: None, find: true });
        t.speak(&tone(9000));
        assert_eq!((t.lives.as_slice(), t.jobs.as_slice()), ([String::new()].as_slice(), [(Kind::Look, 3000)].as_slice()));
        t.take.end();
        assert_eq!(t.take.next(t.now).unwrap().known(), Some("en"));
        let mut t = Try::new(2600);
        t.take = Take::new(Pace { live: false, before: None, find: false });
        assert!(t.speak(&tone(9000)).jobs.is_empty(), "with one language there is nothing to find");
    }

    #[test]
    fn silence_and_clicks_send_nothing() {
        let mut t = Try::new(300);
        t.speak(&quiet(8000)).speak(&tone(150)).speak(&quiet(8000));
        // Keys, which together are as long as a word.
        for _ in 0..10 {
            t.speak(&[tone(60), quiet(240)].concat());
        }
        assert!(t.take.sound.len() < 16 * 6000, "quiet is dropped");
        assert_eq!((t.end(), t.jobs.len()), (Ok(String::new()), 0));
        assert_eq!((Try::new(300).end(), t.take.said().unwrap().unwrap().1), (Ok(String::new()), String::new()));
    }

    #[test]
    fn trouble_on_the_way_loses_nothing_and_trouble_at_the_end_is_told() {
        let mut t = Try::new(300);
        t.engine.trouble = Some(Trouble::Away);
        t.speak(&tone(6000)).speak(&quiet(900));
        assert!(t.jobs.len() < 6, "it does not ask all the time: {:?}", t.jobs);
        assert_eq!(t.end(), Err(Trouble::Away));
        assert!(t.take.next(t.now).is_none());
        t.engine.trouble = None;
        assert_eq!(t.end().unwrap().split(' ').count(), 15, "the end may be asked for again");
    }

    #[test]
    fn a_piece_may_come_twice_and_a_hole_is_named() {
        let mut t = Try::new(300);
        let all = tone(400);
        t.take.sound(0, &all[..8000]).unwrap();
        t.take.sound(4000, &all[4000..]).unwrap();
        t.take.sound(0, &all[..8000]).unwrap();
        assert_eq!(t.take.progress().next, 12_800);
        assert_eq!(t.take.sound, sound::samples(&all).unwrap());
        assert_eq!(t.take.sound(20_000, &all), Err(NotTaken::Gap(12_800)));
        assert_eq!(t.take.sound(12_800, &[1, 2, 3]), Err(NotTaken::BadSound));
        assert_eq!(t.take.sound(3, &[1, 2]), Err(NotTaken::BadSound));
        t.take.end();
        assert_eq!(t.take.sound(12_800, &all), Err(NotTaken::Ended));
    }

    #[test]
    fn ten_minutes_are_the_most_and_nothing_is_printed() {
        let mut t = Try::new(300);
        t.take.got = 19_199_998;
        t.take.sound(19_199_998, &[0, 0]).unwrap();
        assert_eq!(t.take.sound(t.take.got, &[0, 0]), Err(NotTaken::TooLong));
        assert_eq!(format!("{:?}", t.take), "Take { ms: 600000, .. }");
    }
}

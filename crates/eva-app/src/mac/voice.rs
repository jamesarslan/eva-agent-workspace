//! The recogniser of macOS behind the message box of a page. `eva_app::voice` says what a page may
//! ask for and what it hears back. Since macOS 26 that is the engine in `ears.rs`, before it the one
//! here. Both work on this Mac: a language that macOS would send to a server is not in the list.
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use eva_app::voice::{self, Hear, Heard, HeardFile, Permission, Permissions, Recogniser, State, Tells, Why, RATE};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, AnyThread};
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{AVAudioCommonFormat, AVAudioFormat, AVAudioPCMBuffer};
use objc2_foundation::{NSArray, NSDate, NSError, NSLocale, NSRunLoop, NSString, NSUserDefaults};
use objc2_speech::*;

use super::ears::{self, Ears};
use super::notify;

/// The page of System Settings where the person allows it.
pub fn settings(of: Permission) -> &'static str {
    match of {
        Permission::Microphone => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        Permission::Speech => "x-apple.systempreferences:com.apple.preference.security?Privacy_SpeechRecognition",
    }
}

/// Reading this asks the person nothing.
pub fn microphone() -> State {
    // SAFETY: a constant and a class getter; audio is one of the two kinds that it takes.
    let status = unsafe { AVMediaTypeAudio.map(|audio| AVCaptureDevice::authorizationStatusForMediaType(audio)) };
    match status {
        Some(AVAuthorizationStatus::Authorized) => State::On,
        Some(AVAuthorizationStatus::NotDetermined) => State::NotAsked,
        _ => State::Off,
    }
}

/// Whether macOS lets the app write down speech. The newer engine needs no permission, so then this
/// is `None`. Reading it asks the person nothing.
pub fn speech() -> Option<State> {
    (!ears::are_here()).then(allowed)
}

fn allowed() -> State {
    // SAFETY: a class getter.
    match unsafe { SFSpeechRecognizer::authorizationStatus() } {
        SFSpeechRecognizerAuthorizationStatus::Authorized => State::On,
        SFSpeechRecognizerAuthorizationStatus::NotDetermined => State::NotAsked,
        _ => State::Off,
    }
}

/// The languages of the system, the preferred one first.
pub fn languages() -> Vec<String> {
    NSLocale::preferredLanguages().iter().map(|language| language.to_string()).collect()
}

/// The languages that the engine of this file writes down on this Mac itself.
pub fn ready() -> Vec<String> {
    // SAFETY: a class getter.
    let all = unsafe { SFSpeechRecognizer::supportedLocales() };
    let mut ready: Vec<_> = all.iter().map(|locale| locale.localeIdentifier().to_string().replace('_', "-"))
        .filter(|language| on_this_mac(language).is_some()).collect();
    ready.sort();
    ready
}

fn on_this_mac(language: &str) -> Option<Retained<SFSpeechRecognizer>> {
    let locale = NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &NSString::from_str(language));
    // SAFETY: an ordinary initializer and a getter.
    unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale).filter(|made| made.supportsOnDeviceRecognition()) }
}

/// Both states as the running app sees them, kept for [`permissions`].
pub fn look() -> (State, Option<State>) {
    let (microphone, speech) = (microphone(), speech());
    for (key, state) in [(MICROPHONE, Some(microphone)), (SPEECH, speech)] {
        if let Some(state) = state {
            NSUserDefaults::standardUserDefaults().setInteger_forKey(state as isize, &NSString::from_str(key));
        }
    }
    (microphone, speech)
}

const MICROPHONE: &str = "microphoneState";
const SPEECH: &str = "speechState";

/// What the app saw last. Before it saw anything macOS has asked nobody.
fn kept(key: &str) -> State {
    let kept = NSUserDefaults::standardUserDefaults().integerForKey(&NSString::from_str(key));
    [State::On, State::Off].into_iter().find(|state| *state as isize == kept).unwrap_or(State::NotAsked)
}

/// What `eva-app permissions` answers when all of them are asked for. macOS counts the microphone
/// to the program that started this one, here Eva's service, so only the app itself can see it.
pub fn permissions(input: &str) -> Option<Result<String, String>> {
    let all = serde_json::from_str::<serde_json::Value>(input).is_ok_and(|asked| asked["all"] == true);
    all.then(|| {
        let notifications = match notify::state()? {
            "on" => State::On,
            "off" => State::Off,
            _ => State::NotAsked,
        };
        let speech = (!ears::are_here()).then(|| kept(SPEECH));
        serde_json::to_string(&Permissions { notifications, microphone: kept(MICROPHONE), speech }).map_err(|why| why.to_string())
    })
}

// ---------------------------------------------------------------------------
// One take
// ---------------------------------------------------------------------------

/// The best recogniser of this macOS for one take. `tell` hears its words and its end.
pub fn recogniser(tell: impl Fn(Tells) + 'static) -> Box<dyn Recogniser> {
    if ears::are_here() { Box::new(Ears::new(tell)) } else { Box::new(Apple::new(tell)) }
}

thread_local! {
    /// The takes that macOS works on, by number. Its answers come on any thread and carry only
    /// the number, so everything else stays on the main one.
    static TAKES: RefCell<HashMap<u64, Rc<Listening>>> = RefCell::default();
    static NEWEST: Cell<u64> = const { Cell::new(0) };
}

fn later(number: u64, then: impl FnOnce(&Listening) + Send + 'static) {
    DispatchQueue::main().exec_async(move || {
        let take = TAKES.with(|takes| takes.borrow().get(&number).cloned());
        if let Some(take) = take {
            then(&take);
        }
    });
}

/// The recogniser of macOS 13 to 15.
struct Apple {
    tell: Option<Box<dyn Fn(Tells)>>,
    number: Option<u64>,
}

impl Apple {
    fn new(tell: impl Fn(Tells) + 'static) -> Self {
        Self { tell: Some(Box::new(tell)), number: None }
    }

    fn take(&self) -> Option<Rc<Listening>> {
        self.number.and_then(|number| TAKES.with(|takes| takes.borrow().get(&number).cloned()))
    }
}

impl Recogniser for Apple {
    fn knows(&self, language: &str) -> bool {
        on_this_mac(language).is_some()
    }

    fn start(&mut self, take: &str, language: &str, hints: &[String]) -> Result<(), Why> {
        let recogniser = on_this_mac(language).ok_or(Why::Language)?;
        let state = allowed();
        let tell = self.tell.take().filter(|_| state != State::Off).ok_or(Why::NotAllowed)?;
        let number = NEWEST.with(|newest| newest.replace(newest.get() + 1) + 1);
        let hints: Vec<_> = hints.iter().map(|hint| NSString::from_str(hint)).collect();
        let listening = Rc::new(Listening {
            take: take.into(), number, recogniser, tell, hints: NSArray::from_retained_slice(&hints), now: RefCell::default(),
        });
        self.number = Some(number);
        TAKES.with(|takes| takes.borrow_mut().insert(number, Rc::clone(&listening)));
        if state == State::On {
            listening.allowed();
            return Ok(());
        }
        let answer = RcBlock::new(move |_| later(number, |take| if allowed() == State::On { take.allowed() } else { take.trouble(Why::NotAllowed) }));
        // SAFETY: the app says in its Info.plist what this is for, and a page asks only after a press.
        unsafe { SFSpeechRecognizer::requestAuthorization(&answer) };
        Ok(())
    }

    fn sound(&mut self, samples: &[i16]) {
        if let Some(take) = self.take() {
            take.now.borrow_mut().waits.extend(samples);
            take.go();
        }
    }

    fn end(&mut self) {
        if let Some(take) = self.take() {
            take.now.borrow_mut().ended = true;
            take.go();
        }
    }

    fn cancel(&mut self) {
        if let Some(take) = self.take() {
            take.forget();
        }
    }
}

impl Drop for Apple {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Listening {
    take: String,
    number: u64,
    recogniser: Retained<SFSpeechRecognizer>,
    hints: Retained<NSArray<NSString>>,
    tell: Box<dyn Fn(Tells)>,
    now: RefCell<Now>,
}

#[derive(Default)]
struct Now {
    allowed: bool,
    /// No more sound comes.
    ended: bool,
    waits: VecDeque<i16>,
    part: Option<Part>,
    parts: u32,
    heard: Heard,
}

struct Part {
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    samples: usize,
    /// It got all its sound. The next one begins when macOS is done with it.
    full: bool,
}

/// What macOS says about one part.
struct Said {
    words: Option<(String, bool)>,
    last: bool,
    error: Option<(String, isize)>,
}

impl Listening {
    fn allowed(&self) {
        self.now.borrow_mut().allowed = true;
        (self.tell)(Tells::Started { take: self.take.clone() });
        self.go();
    }

    /// Give macOS the sound that waits, one part after the other.
    fn go(&self) {
        let mut now = self.now.borrow_mut();
        while now.allowed && !now.part.as_ref().is_some_and(|part| part.full) {
            if now.waits.is_empty() && !(now.ended && now.part.is_some()) {
                let over = now.ended;
                drop(now);
                return if over { self.over() };
            }
            if now.part.is_none() {
                now.parts += 1;
                now.part = Some(self.begin(now.parts));
            }
            let len = now.waits.len().min(RATE * 3 / 10);
            let piece: Vec<i16> = now.waits.drain(..len).collect();
            let done = now.ended && now.waits.is_empty();
            let Some(part) = now.part.as_mut() else { return };
            part.hear(&piece);
            if done || voice::next_part(part.samples, voice::is_quiet(&piece)) {
                part.full = true;
                // SAFETY: an ordinary call.
                unsafe { part.request.endAudio() };
                self.wait_for(now.parts);
            }
        }
    }

    fn begin(&self, part: u32) -> Part {
        let number = self.number;
        let answer = RcBlock::new(move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            // SAFETY: null, or valid objects for the length of this call. The metadata is there
            // when a stretch of speech is complete.
            let said = unsafe {
                Said {
                    words: result.as_ref().map(|result| {
                        let complete: Option<Retained<AnyObject>> = msg_send![result, speechRecognitionMetadata];
                        (result.bestTranscription().formattedString().to_string(), complete.is_some())
                    }),
                    last: result.as_ref().is_some_and(|result| result.isFinal()),
                    error: error.as_ref().map(|error| (error.domain().to_string(), error.code())),
                }
            };
            later(number, move |take| take.heard(part, said));
        });
        // SAFETY: ordinary calls. `on_this_mac` has made sure that this recogniser needs no
        // server, and the request insists on it.
        unsafe {
            let request = SFSpeechAudioBufferRecognitionRequest::new();
            request.setRequiresOnDeviceRecognition(true);
            request.setShouldReportPartialResults(true);
            request.setTaskHint(SFSpeechRecognitionTaskHint::Dictation);
            request.setAddsPunctuation(true);
            request.setContextualStrings(&self.hints);
            let task = self.recogniser.recognitionTaskWithRequest_resultHandler(&request, &answer);
            Part { request, task, samples: 0, full: false }
        }
    }

    fn heard(&self, part: u32, said: Said) {
        let mut now = self.now.borrow_mut();
        if now.parts != part || now.part.is_none() {
            return;
        }
        if let Some((text, complete)) = said.words {
            now.heard.words(&text, complete || said.last);
        }
        if let Some((domain, code)) = said.error.as_ref().filter(|(domain, code)| !voice::only_ends(domain, *code, now.heard.has_words())) {
            eprintln!("macOS did not write the speech down: {domain} {code}");
            drop(now);
            return self.trouble(if allowed() == State::On { Why::Away } else { Why::NotAllowed });
        }
        let over = said.last || said.error.is_some();
        if over {
            now.part = None;
            now.heard.part_ends();
        }
        let (committed, live) = now.heard.told();
        drop(now);
        (self.tell)(Tells::Words { take: self.take.clone(), committed, live, last: false });
        if over {
            self.go();
        }
    }

    /// macOS has five seconds for the last words of a part. Then the ones that are there count.
    fn wait_for(&self, part: u32) {
        let number = self.number;
        let Ok(when) = DispatchTime::try_from(Duration::from_secs(5)) else { return };
        let _ = DispatchQueue::main().after(when, move || later(number, move |take| {
            let mut now = take.now.borrow_mut();
            if now.parts != part || now.part.is_none() {
                return;
            }
            if let Some(part) = now.part.take() {
                part.stop();
            }
            now.heard.part_ends();
            drop(now);
            take.go();
        }));
    }

    fn over(&self) {
        let (committed, _) = self.now.borrow().heard.told();
        self.forget();
        (self.tell)(Tells::Words { take: self.take.clone(), committed, live: String::new(), last: true });
    }

    fn trouble(&self, why: Why) {
        self.forget();
        (self.tell)(Tells::Trouble { take: self.take.clone(), why });
    }

    fn forget(&self) {
        TAKES.with(|takes| takes.borrow_mut().remove(&self.number));
        let part = self.now.borrow_mut().part.take();
        if let Some(part) = part {
            part.stop();
        }
    }
}

impl Part {
    fn hear(&mut self, samples: &[i16]) {
        self.samples += samples.len();
        // SAFETY: the buffer has room for exactly these samples: 16 bit, one channel.
        unsafe {
            let format = AVAudioFormat::initWithCommonFormat_sampleRate_channels_interleaved(
                AVAudioFormat::alloc(), AVAudioCommonFormat::PCMFormatInt16, RATE as f64, 1, true,
            );
            let buffer = format.and_then(|format| AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), &format, samples.len() as u32));
            let Some((buffer, place)) = buffer.and_then(|buffer| NonNull::new(buffer.int16ChannelData()).map(|place| (buffer, place))) else { return };
            buffer.setFrameLength(samples.len() as u32);
            std::ptr::copy_nonoverlapping(samples.as_ptr(), place.read().as_ptr(), samples.len());
            self.request.appendAudioPCMBuffer(&buffer);
        }
    }

    fn stop(&self) {
        // SAFETY: an ordinary call.
        unsafe { self.task.cancel() };
    }
}

// ---------------------------------------------------------------------------
// `eva-app hear`
// ---------------------------------------------------------------------------

/// Write one file down, at the pace of speech. This never asks the person.
pub fn hear(input: &str) -> Result<String, String> {
    let wants: Hear = serde_json::from_str(input).map_err(|why| format!("This needs {{\"file\", \"language\", \"hints\"}}: {why}"))?;
    let (known, asked) = (Rc::new(Cell::new(false)), Instant::now());
    let knows = Rc::clone(&known);
    ears::look(move |_| knows.set(true));
    work_until(|| known.get() || asked.elapsed() > Duration::from_secs(10));
    if speech().is_some_and(|state| state != State::On) {
        return Err("macOS does not let Eva write down speech yet. Press the microphone in the Eva app once and allow it.".into());
    }
    let sound = voice::wav(Path::new(&wants.file))?;
    let heard = Rc::new(RefCell::new((None, None)));
    let told = Rc::clone(&heard);
    let mut engine = recogniser(move |tells| {
        let mut heard = told.borrow_mut();
        match tells {
            Tells::Words { committed, last: true, .. } => heard.1 = Some((Instant::now(), Ok(committed))),
            Tells::Words { .. } => _ = heard.0.get_or_insert_with(Instant::now),
            Tells::Trouble { why, .. } => heard.1 = Some((Instant::now(), Err(why))),
            Tells::Started { .. } | Tells::Hello { .. } | Tells::Fetch { .. } => {}
        }
    });
    if !engine.knows(&wants.language) {
        return Err(sentence(Why::Language));
    }
    engine.start("hear", &wants.language, &wants.hints).map_err(sentence)?;
    let start = Instant::now();
    for (n, piece) in (1..).zip(sound.chunks(RATE * 3 / 10)) {
        work_until(|| start.elapsed() >= Duration::from_millis(300) * n || heard.borrow().1.is_some());
        engine.sound(piece);
    }
    engine.end();
    let end = Instant::now();
    work_until(|| heard.borrow().1.is_some() || end.elapsed() > Duration::from_secs(60));
    let (first, over) = heard.take();
    let (when, text) = over.ok_or("macOS did not answer.")?;
    let ms = |from: Instant, to: Instant| to.saturating_duration_since(from).as_millis() as u64;
    let text = text.map_err(sentence)?;
    let answer = HeardFile { text, first_ms: ms(start, first.unwrap_or(when)), final_ms: ms(end, when) };
    serde_json::to_string(&answer).map_err(|why| why.to_string())
}

fn sentence(why: Why) -> String {
    match why {
        Why::NotAllowed => "macOS does not let Eva write down speech.",
        Why::Language => "This Mac does not have that language.",
        Why::Away => "macOS did not write the speech down.",
    }.into()
}

/// Let macOS answer until `done`. There is no window here that would do it.
fn work_until(done: impl Fn() -> bool) {
    while !done() {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.005));
        std::thread::sleep(Duration::from_millis(5));
    }
}

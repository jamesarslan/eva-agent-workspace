//! The way to `ears.swift`, the speech engine of macOS 26. `eva_app::ears` says what its messages
//! mean. The engine answers on any thread with nothing but a number, so everything else stays here
//! on the main one, and an answer for something that is gone finds nobody.
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{c_char, CStr, CString};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use eva_app::ears::{Hearing, Languages, Listener, Said};
use eva_app::voice::{Recogniser, Tells, Why};
use objc2_foundation::{NSOperatingSystemVersion, NSProcessInfo};

use super::voice::languages;

type Tell = extern "C" fn(usize, i32, *const c_char);

#[cfg(ears)]
#[link(name = "ears", kind = "static")]
extern "C" {
    fn ears_open(number: usize, dictation: bool, language: *const c_char, names: *const c_char, tell: Tell);
    fn ears_hear(number: usize, samples: *const i16, count: isize);
    fn ears_end(number: usize);
    fn ears_cancel(number: usize);
    fn ears_languages(number: usize, tell: Tell);
    fn ears_fetch(number: usize, dictation: bool, language: *const c_char, tell: Tell);
}

/// The app was built without Swift. Nothing calls these then, because [`are_here`] says no.
#[cfg(not(ears))]
mod none {
    use super::{c_char, Tell};
    pub unsafe fn ears_open(_: usize, _: bool, _: *const c_char, _: *const c_char, _: Tell) {}
    pub unsafe fn ears_hear(_: usize, _: *const i16, _: isize) {}
    pub unsafe fn ears_end(_: usize) {}
    pub unsafe fn ears_cancel(_: usize) {}
    pub unsafe fn ears_languages(_: usize, _: Tell) {}
    pub unsafe fn ears_fetch(_: usize, _: bool, _: *const c_char, _: Tell) {}
}
#[cfg(not(ears))]
use none::*;

/// macOS said the last time that it writes no language down with it on this Mac.
static IDLE: AtomicBool = AtomicBool::new(false);

/// Whether this app and this macOS have the engine, and it does something. Else the older one is used.
pub fn are_here() -> bool {
    are_built_in() && !IDLE.load(Ordering::Relaxed)
}

fn are_built_in() -> bool {
    let needed = NSOperatingSystemVersion { majorVersion: 26, minorVersion: 0, patchVersion: 0 };
    cfg!(ears) && NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(needed)
}

thread_local! {
    /// Who hears the answers, by number.
    static HEARERS: RefCell<HashMap<usize, Rc<dyn Fn(&Said)>>> = RefCell::default();
    static NEWEST: Cell<usize> = const { Cell::new(0) };
    /// What macOS said last about its languages.
    static KNOWN: RefCell<Languages> = RefCell::default();
}

extern "C" fn told(number: usize, kind: i32, text: *const c_char) {
    // SAFETY: Swift hands over a C string that lives as long as this call.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    if let Some(said) = Said::read(kind, &text) {
        DispatchQueue::main().exec_async(move || deliver(number, &said));
    }
}

fn deliver(number: usize, said: &Said) {
    let hearer = HEARERS.with(|all| match said.is_last() {
        true => all.borrow_mut().remove(&number),
        false => all.borrow().get(&number).cloned(),
    });
    let Some(hearer) = hearer else { return };
    if let Said::Failed(why) = said {
        eprintln!("The speech engine of macOS: {why}");
    }
    hearer(said);
}

/// Ask the engine for something. `hears` gets all its answers until the last one.
fn ask(hears: impl Fn(&Said) + 'static, begin: impl FnOnce(usize)) -> usize {
    let number = NEWEST.with(|newest| newest.replace(newest.get() + 1) + 1);
    HEARERS.with(|all| all.borrow_mut().insert(number, Rc::new(hears)));
    begin(number);
    number
}

/// Something that the engine does. It stops when this goes, and nothing is heard of it any more.
pub struct Job(usize);

impl Drop for Job {
    fn drop(&mut self) {
        // It may own a page, so it goes only when nobody holds the list.
        let hearer = HEARERS.with(|all| all.borrow_mut().remove(&self.0));
        drop(hearer);
        // SAFETY: a number that is over does nothing.
        unsafe { ears_cancel(self.0) };
    }
}

/// Read which languages macOS has now, none without the engine. This downloads nothing and asks the
/// person nothing. When there are none, [`are_here`] says no until the next look.
pub fn look(then: impl FnOnce(&Languages) + 'static) {
    if !are_built_in() {
        return then(&Languages::default());
    }
    let then = Cell::new(Some(then));
    ask(
        move |said| {
            if let Said::Languages(known) = said {
                IDLE.store(known.is_empty(), Ordering::Relaxed);
                KNOWN.with(|kept| kept.replace(known.clone()));
                if let Some(then) = then.take() {
                    then(known);
                }
            }
        },
        // SAFETY: `told` is there as long as the program.
        |number| unsafe { ears_languages(number, told) },
    );
}

/// Let macOS download `language`. `None` when it has no such language.
pub fn fetch(language: &str, hears: impl Fn(&Said) + 'static) -> Option<Job> {
    let Listener { language, dictation } = KNOWN.with(|known| known.borrow().to_fetch(language, &languages()))?;
    let language = text(&language);
    // SAFETY: the text lives longer than the call, which copies it.
    Some(Job(ask(hears, |number| unsafe { ears_fetch(number, dictation, language.as_ptr(), told) })))
}

fn text(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

/// The recogniser for one take. `tell` hears its words and its end.
pub struct Ears {
    tell: Option<Box<dyn Fn(Tells)>>,
    job: Option<Job>,
}

/// So long macOS may need to load a language.
const OPENS: Duration = Duration::from_secs(10);

impl Ears {
    pub fn new(tell: impl Fn(Tells) + 'static) -> Self {
        Self { tell: Some(Box::new(tell)), job: None }
    }

    fn listener(language: &str) -> Option<Listener> {
        KNOWN.with(|known| known.borrow().listener(language, &languages()))
    }
}

impl Recogniser for Ears {
    fn knows(&self, language: &str) -> bool {
        Self::listener(language).is_some()
    }

    fn start(&mut self, take: &str, language: &str, hints: &[String]) -> Result<(), Why> {
        let Listener { language, dictation } = Self::listener(language).ok_or(Why::Language)?;
        let tell = self.tell.take().ok_or(Why::Away)?;
        let hearing = RefCell::new(Hearing::new(take));
        let hears = move |said: &Said| {
            let tells = hearing.borrow_mut().hears(said);
            if let Some(tells) = tells {
                tell(tells);
            }
        };
        let (language, names) = (text(&language), text(&hints.join("\n")));
        // SAFETY: the texts live longer than the call, which copies them.
        let number = ask(hears, |number| unsafe { ears_open(number, dictation, language.as_ptr(), names.as_ptr(), told) });
        self.job = Some(Job(number));
        if let Ok(late) = DispatchTime::try_from(OPENS) {
            let _ = DispatchQueue::main().after(late, move || deliver(number, &Said::Late));
        }
        Ok(())
    }

    fn sound(&mut self, samples: &[i16]) {
        if let Some(Job(number)) = self.job {
            // SAFETY: the samples live longer than the call, which copies them.
            unsafe { ears_hear(number, samples.as_ptr(), samples.len() as isize) };
        }
    }

    fn end(&mut self) {
        if let Some(Job(number)) = self.job {
            // SAFETY: a number that is over does nothing.
            unsafe { ears_end(number) };
        }
    }

    fn cancel(&mut self) {
        self.job = None;
    }
}

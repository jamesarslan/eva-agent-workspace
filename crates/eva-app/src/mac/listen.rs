//! Which page of the app listens, and the way of its words back to it. `eva_app::voice` has the
//! rules, `super::voice` the recogniser of macOS.
use std::cell::{Cell, OnceCell, RefCell};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Instant;

use block2::RcBlock;
use dispatch2::MainThreadBound;
use eva_app::ears::Fetching;
use eva_app::voice::{may_fetch, may_listen, tell_script, Fetch, Pressed, Recogniser, Says, State, Take, Takes, Tells, Wants, Why};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, Message};
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSWindow};
use objc2_foundation::{NSKeyValueObservingOptions, NSObjectNSKeyValueObserverRegistration};
use objc2_web_kit::*;

use super::ears::{self, Job};
use super::voice;
use super::window::{on_main, open_outside, run_in, string, with_app, App};

/// The property of a web view that says whether its page has the microphone.
const CAPTURE: &str = "microphoneCaptureState";

#[derive(Default)]
pub struct Listens {
    takes: RefCell<Takes<Retained<WKWebView>, Box<dyn Recogniser>>>,
    /// The languages that macOS downloads, by the word of the page for them.
    fetches: RefCell<Vec<(String, Rc<RefCell<Fetching>>, Job)>>,
    pressed: Cell<Option<Pressed>>,
    /// Whether macOS has not asked for the microphone yet. It is kept because reading it takes
    /// too long for every key.
    not_asked: Cell<bool>,
    monitor: OnceCell<Retained<AnyObject>>,
}

impl App {
    fn listens(&self) -> &Listens {
        &self.ivars().listens
    }

    /// Remember in which window the last press was, and when. Which key it was stays with macOS.
    pub(super) fn watch_presses(&self) {
        let pressed = RcBlock::new(|event: NonNull<NSEvent>| {
            // SAFETY: macOS hands over a valid object, and gets the same one back.
            let window = unsafe { event.as_ref() }.windowNumber();
            with_app(|app| {
                let listens = app.listens();
                listens.pressed.set(Some(Pressed { window, at: Instant::now(), not_asked: listens.not_asked.get() }));
            });
            event.as_ptr()
        });
        let presses = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown | NSEventMask::KeyDown;
        // SAFETY: the block returns the event that it got.
        if let Some(monitor) = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(presses, &pressed) } {
            let _ = self.listens().monitor.set(monitor);
        }
        self.look_at_microphone();
    }

    /// The person may have changed it in System Settings.
    pub(super) fn look_at_microphone(&self) {
        std::thread::spawn(|| {
            let (microphone, _) = voice::look();
            on_main(move |app| app.listens().not_asked.set(microphone == State::NotAsked));
        });
    }

    fn pressed_in(&self, web: &WKWebView, wants: Wants) -> bool {
        let window = web.window().map(|window| window.windowNumber());
        window.is_some_and(|window| may_listen(Wants { window, ..wants }, self.listens().pressed.get(), Instant::now()))
    }

    /// The answer to a page that asks for the microphone. macOS has asked the person before.
    pub(super) fn may_hear(&self, web: &WKWebView, origin: &WKSecurityOrigin, frame: &WKFrameInfo, kind: WKMediaCaptureType) -> bool {
        // SAFETY: a plain getter of an object that WebKit just handed over.
        let main_frame = unsafe { frame.isMainFrame() };
        let own_origin = origin_of(origin) == self.address_of(web).origin();
        let may = self.pressed_in(web, Wants { microphone_alone: kind == WKMediaCaptureType::Microphone, main_frame, own_origin, window: 0 });
        self.look_at_microphone();
        may
    }

    /// A page of an Eva talks about speech.
    pub(super) fn page_says(&self, web: &WKWebView, says: Says) {
        match says {
            Says::Hello {} => {
                let web = MainThreadBound::new(web.retain(), self.mtm());
                self.hello(move |app, hello| run_in(web.get(app.mtm()), &tell_script(&hello)));
            }
            Says::Start { take, language, hints } => self.begin_take(web, take, &language, &hints),
            Says::Sound { take, from, pcm } => self.in_take(web, &take, |take| take.sound(from, &pcm)),
            Says::End { take } => self.in_take(web, &take, Take::end),
            Says::Cancel { take } => self.listens().takes.borrow_mut().end(&web.retain(), &take),
            Says::Fetch { language } => self.fetch(web, &language),
            Says::StopFetch { language } => {
                let stopped = self.fetch_ends(&language).and_then(|fetching| fetching.borrow_mut().stop());
                if let Some(tells) = stopped {
                    self.tell_pages(&tells);
                }
            }
            Says::Settings { of } => open_outside(voice::settings(of)),
        }
    }

    /// What this Mac can write down, and what the person allowed. Reading it takes a moment.
    fn hello(&self, then: impl FnOnce(&App, Tells) + Send + 'static) {
        ears::look(move |known| {
            let (ready, can_fetch) = (known.ready(), known.can_fetch());
            std::thread::spawn(move || {
                let (languages, (microphone, speech)) = (voice::languages(), voice::look());
                // The older engine has a list of its own.
                let ready = if speech.is_some() { voice::ready() } else { ready };
                on_main(move |app| {
                    app.listens().not_asked.set(microphone == State::NotAsked);
                    then(app, Tells::Hello { languages, ready, can_fetch, microphone, speech });
                });
            });
        });
    }

    /// The languages are the ones of this Mac, so the page of every window hears of them.
    fn tell_pages(&self, tells: &Tells) {
        for window in NSApplication::sharedApplication(self.mtm()).windows() {
            if let Some(web) = page_of(&window) {
                run_in(&web, &tell_script(tells));
            }
        }
    }

    /// Download a language, but only after a press in the window that asks for it.
    fn fetch(&self, web: &WKWebView, language: &str) {
        // Another page began it.
        if let Some((_, fetching, _)) = self.listens().fetches.borrow().iter().find(|(one, ..)| one == language) {
            return run_in(web, &tell_script(&fetching.borrow().now()));
        }
        let (fetching, begun) = Fetching::new(language);
        let fetching = Rc::new(RefCell::new(fetching));
        let (hears, name) = (Rc::clone(&fetching), language.to_owned());
        let pressed = web.window().is_some_and(|window| may_fetch(window.windowNumber(), self.listens().pressed.get(), Instant::now()));
        let job = pressed.then(|| ears::fetch(language, move |said| {
            let Some(tells) = hears.borrow_mut().hears(said) else { return };
            with_app(|app| {
                if !matches!(tells, Tells::Fetch { state: Fetch::Running, .. }) {
                    app.fetch_ends(&name);
                }
                if !matches!(tells, Tells::Fetch { state: Fetch::Ready, .. }) {
                    return app.tell_pages(&tells);
                }
                // The new list goes first, or a page would offer the language once more.
                app.hello(move |app, hello| {
                    app.tell_pages(&hello);
                    app.tell_pages(&tells);
                });
            });
        })).flatten();
        let Some(job) = job else {
            return run_in(web, &tell_script(&Tells::Fetch { language: language.into(), state: Fetch::Failed, percent: 0 }));
        };
        self.listens().fetches.borrow_mut().push((language.into(), fetching, job));
        self.tell_pages(&begun);
    }

    /// Whatever still runs of it stops here.
    fn fetch_ends(&self, language: &str) -> Option<Rc<RefCell<Fetching>>> {
        let mut fetches = self.listens().fetches.borrow_mut();
        let at = fetches.iter().position(|(one, ..)| one == language)?;
        let (_, fetching, job) = fetches.swap_remove(at);
        drop(fetches);
        drop(job);
        Some(fetching)
    }

    fn in_take(&self, web: &WKWebView, id: &str, then: impl FnOnce(&mut Take<Box<dyn Recogniser>>)) {
        if let Some(take) = self.listens().takes.borrow_mut().of(&web.retain(), id) {
            then(take);
        }
    }

    fn begin_take(&self, web: &WKWebView, id: String, language: &str, hints: &[String]) {
        // Without a press nothing makes macOS ask.
        let pressed = self.pressed_in(web, Wants { microphone_alone: true, main_frame: true, own_origin: true, window: 0 });
        let page = web.retain();
        let begun = self.listens().takes.borrow_mut().begin(web.retain(), || {
            if voice::speech() == Some(State::NotAsked) && !pressed {
                return Err(Why::NotAllowed);
            }
            let engine = voice::recogniser(move |tells| {
                run_in(&page, &tell_script(&tells));
                if let Tells::Words { take, last: true, .. } | Tells::Trouble { take, .. } = tells {
                    let page = MainThreadBound::new(page.clone(), page.mtm());
                    on_main(move |app| app.listens().takes.borrow_mut().end(page.get(app.mtm()), &take));
                }
            });
            Take::start(engine, &id, language, hints)
        });
        if let Err(why) = begun {
            run_in(web, &tell_script(&Tells::Trouble { take: id, why }));
        }
    }

    /// The page is gone, and what it said goes with it.
    pub(super) fn end_takes(&self, web: &WKWebView) {
        self.listens().takes.borrow_mut().leave(&web.retain());
    }

    /// Follow whether the page has the microphone, to say so in the title bar.
    pub(super) fn watch_capture(&self, web: &WKWebView) {
        // SAFETY: the app lives longer than its windows, and `changed` in `window.rs` takes the news.
        unsafe { web.addObserver_forKeyPath_options_context(self, &string(CAPTURE), NSKeyValueObservingOptions::empty(), std::ptr::null_mut()) };
    }

    /// The person closed the window. The main one only hides, so its page stays and keeps the
    /// words it has.
    pub(super) fn window_goes(&self, window: &NSWindow, hides: bool) {
        let Some(web) = page_of(window) else { return };
        if hears(&web) {
            // SAFETY: an ordinary call on the main thread.
            unsafe { web.setMicrophoneCaptureState_completionHandler(WKMediaCaptureState::None, None) };
        }
        if !hides {
            self.end_takes(&web);
            // SAFETY: `window` began to observe it when it made the window.
            unsafe { web.removeObserver_forKeyPath(self, &string(CAPTURE)) };
        }
    }

    /// The words under the title: whether a page listens, else what stands there anyway.
    pub(super) fn name_window(&self, web: &WKWebView) {
        let Some(window) = web.window() else { return };
        let other = self.visit_of(web).map(|visit| visit.at()).unwrap_or_default();
        window.setSubtitle(&string(if hears(web) { "Listening" } else { &other }));
    }
}

fn page_of(window: &NSWindow) -> Option<Retained<WKWebView>> {
    window.contentView().and_then(|view| view.downcast::<WKWebView>().ok())
}

fn hears(web: &WKWebView) -> bool {
    // SAFETY: a plain getter on the main thread.
    unsafe { web.microphoneCaptureState() != WKMediaCaptureState::None }
}

pub(super) fn origin_of(origin: &WKSecurityOrigin) -> String {
    // SAFETY: plain getters of an object that WebKit just handed over.
    unsafe { format!("{}://{}:{}", origin.protocol(), origin.host(), origin.port()) }
}

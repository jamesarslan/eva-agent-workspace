//! The windows that show the Eva of another computer. Each keeps its pages, its settings and the
//! sign-in there in its own memory. All of it ends with the window.
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use eva_app::computers::{self, Asks, Computer};
use eva_app::home::{self, Address};
use eva_app::start::{Does, Page, Press};
use eva_app::voice;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{DefinedClass, MainThreadOnly};
use objc2_app_kit::NSWindow;
use objc2_foundation::{NSPoint, NSURLRequest, NSURL};
use objc2_web_kit::{WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};

use super::window::{load_own_page, on_main, run_in, string, App};

pub struct Visit {
    pub web: Retained<WKWebView>,
    window: Retained<NSWindow>,
    computer: RefCell<Computer>,
    /// Where its pages come from, once there was an answer.
    address: RefCell<Option<Address>>,
    /// The page of the app itself, while there is none of that Eva.
    page: RefCell<Option<Page>>,
    /// Only the answer to the newest question counts.
    turn: Cell<u32>,
}

impl App {
    pub(super) fn visit_of(&self, web: &WKWebView) -> Option<Rc<Visit>> {
        self.ivars().visits.borrow().iter().find(|visit| std::ptr::eq(&*visit.web, web)).cloned()
    }

    pub(super) fn visit_in_front(&self) -> Option<Rc<Visit>> {
        self.ivars().visits.borrow().iter().find(|visit| visit.window.isKeyWindow()).cloned()
    }

    fn visit_to(&self, address: &str) -> Option<Rc<Visit>> {
        self.ivars().visits.borrow().iter().find(|visit| visit.computer.borrow().address == address).cloned()
    }

    /// Whose pages stay inside this window.
    pub(super) fn address_of(&self, web: &WKWebView) -> Address {
        match self.visit_of(web) {
            Some(visit) => visit.address.borrow().clone().unwrap_or_else(Address::nowhere),
            None => self.ivars().address.borrow().clone(),
        }
    }

    /// Open the Eva of a computer, or bring its window to the front.
    pub(super) fn visit(&self, computer: &Computer) {
        let open = self.visit_to(&computer.address);
        let visit = open.clone().unwrap_or_else(|| self.new_visit(computer));
        visit.window.makeKeyAndOrderFront(None);
        self.come_forward();
        if open.is_none() || visit.page.borrow().is_some() {
            self.connect(&visit, false);
        }
    }

    /// A page of this Mac's Eva asked for it. The list can be some seconds old.
    pub(super) fn open_named(&self, name: &str) {
        let known = self.ivars().computers.borrow().iter().find(|computer| computer.name == name).cloned();
        if let Some(computer) = known {
            return self.visit(&computer);
        }
        let (data, name) = (self.ivars().data.clone(), name.to_owned());
        std::thread::spawn(move || {
            // No answer says nothing about the computers.
            let Some(saved) = home::token(&data).and_then(|token| computers::saved(&Address::of(&data), &token)) else { return };
            on_main(move |app| {
                app.computers_are(saved);
                let found = app.ivars().computers.borrow().iter().find(|computer| computer.name == name).cloned();
                if let Some(computer) = found {
                    app.visit(&computer);
                }
            });
        });
    }

    fn new_visit(&self, computer: &Computer) -> Rc<Visit> {
        let main = self.mtm();
        // SAFETY: main thread; the delegate lives as long as the app. Nothing of this window is
        // written to the disk, and nothing of the main window is in it.
        let config = unsafe {
            let config = WKWebViewConfiguration::new(main);
            config.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(main));
            config.preferences().setElementFullscreenEnabled(true);
            for name in ["eva", voice::HANDLER] {
                config.userContentController().addScriptMessageHandler_name(ProtocolObject::from_ref(self), &string(name));
            }
            config
        };
        let (window, web) = self.window(&config);
        window.center();
        if !window.setFrameAutosaveName(&string("eva-there")) {
            window.cascadeTopLeftFromPoint(NSPoint::new(40.0, 40.0));
        }
        self.kept_zoom(&web);
        let visit = Rc::new(Visit {
            web,
            window,
            computer: RefCell::new(computer.clone()),
            address: RefCell::default(),
            page: RefCell::default(),
            turn: Cell::default(),
        });
        visit.is(computer);
        self.ivars().visits.borrow_mut().push(Rc::clone(&visit));
        self.name_window(&visit.web);
        visit
    }

    /// Ask for a new link and open it. `start` first starts the Eva there.
    pub(super) fn connect(&self, visit: &Rc<Visit>, start: bool) {
        let computer = visit.computer.borrow().clone();
        let before = visit.here();
        visit.put(computers::connecting(&computer));
        let (data, turn) = (self.ivars().data.clone(), visit.next_turn());
        std::thread::spawn(move || {
            let way = ask(&data, &computer, start);
            on_main(move |app| {
                let Some(visit) = app.visit_to(&computer.address).filter(|visit| visit.turn.get() == turn) else { return };
                match way {
                    Ok(way) => {
                        visit.show(way.to(before.as_deref()));
                        computers::remember(&app.ivars().data, Some(&computer.address));
                    }
                    Err(why) => visit.put(computers::not_open(&computer, why)),
                }
            });
        });
    }

    /// The page did not come, although there was a link to it.
    pub(super) fn lost(&self, visit: &Visit) {
        let computer = visit.computer.borrow().clone();
        visit.put(computers::not_open(&computer, computers::no_answer(&computer)));
    }

    /// The computer that was open when the app ended comes back when it answers now. The app asks
    /// once, and no window waits for it.
    pub(super) fn visit_last(&self) {
        if self.ivars().opened_last.replace(true) {
            return;
        }
        let data = self.ivars().data.clone();
        std::thread::spawn(move || {
            let saved = home::token(&data).and_then(|token| computers::saved(&Address::of(&data), &token));
            let Some(computer) = saved.and_then(|saved| computers::last(&data, &saved)) else { return };
            let Ok(way) = ask(&data, &computer, false) else { return };
            on_main(move |app| {
                if app.visit_to(&computer.address).is_none() {
                    let visit = app.new_visit(&computer);
                    visit.show(way);
                    visit.window.makeKeyAndOrderFront(None);
                }
            });
        });
    }

    /// What a page in such a window says. A page of the other computer can only ask to come in
    /// again there.
    pub(super) fn said_there(&self, visit: &Rc<Visit>, own_page: bool, text: &str) {
        let page = visit.page.borrow().clone();
        match page.filter(|_| own_page) {
            Some(page) => match serde_json::from_str::<Press>(text).map(|press| press.does) {
                Ok(Does::Ready) => run_in(&visit.web, &format!("show({})", serde_json::to_string(&page).unwrap_or_default())),
                Ok(Does::Open) => self.connect(visit, false),
                Ok(Does::Start) => self.connect(visit, true),
                _ => {}
            },
            None if serde_json::from_str::<Asks>(text).is_ok() => self.connect(visit, false),
            None => {}
        }
    }

    /// The saved computers, read again. A window follows a new name and ends with its computer.
    pub(super) fn computers_are(&self, now: Vec<Computer>) {
        let visits = self.ivars().visits.borrow().clone();
        for visit in visits {
            let before = visit.computer.borrow().clone();
            match now.iter().find(|computer| computer.address == before.address) {
                Some(computer) => {
                    visit.is(computer);
                    self.name_window(&visit.web);
                }
                None if visit.address.borrow().is_some() => {
                    visit.next_turn();
                    visit.address.replace(None);
                    visit.put(computers::removed(&before));
                    computers::remember(&self.ivars().data, None);
                }
                None => {}
            }
        }
        self.ivars().computers.replace(now);
    }

    /// The person closed a window. The way to that computer ends by itself when nobody uses it.
    pub(super) fn visit_ends(&self, closed: &NSWindow) {
        let ended = {
            let mut visits = self.ivars().visits.borrow_mut();
            let at = visits.iter().position(|visit| std::ptr::eq(&*visit.window, closed));
            at.map(|at| visits.remove(at))
        };
        if ended.is_some() {
            let left = self.ivars().visits.borrow().last().map(|visit| visit.computer.borrow().address.clone());
            computers::remember(&self.ivars().data, left.as_deref());
        }
    }
}

fn ask(data: &std::path::Path, computer: &Computer, start: bool) -> Result<computers::Way, computers::Refused> {
    let (address, token) = (Address::of(data), home::token(data).unwrap_or_default());
    if start {
        computers::start(&address, &token, &computer.name)?;
    }
    computers::open(&address, &token, &computer.name)
}

impl Visit {
    fn next_turn(&self) -> u32 {
        self.turn.set(self.turn.get() + 1);
        self.turn.get()
    }

    fn is(&self, computer: &Computer) {
        self.window.setTitle(&string(&computer.title()));
        self.computer.replace(computer.clone());
    }

    /// Where that computer is, in the words of the person's list.
    pub(super) fn at(&self) -> String {
        self.computer.borrow().address.clone()
    }

    /// The page of that Eva that stands in the window (`#/...`).
    fn here(&self) -> Option<String> {
        // SAFETY: a plain getter on the main thread.
        let url = unsafe { self.web.URL() }?;
        url.fragment().map(|page| format!("#{page}"))
    }

    fn put(&self, page: Page) {
        self.page.replace(Some(page));
        load_own_page(&self.web);
    }

    fn show(&self, way: computers::Way) {
        self.page.replace(None);
        self.address.replace(Some(way.address));
        if let Some(url) = NSURL::URLWithString(&string(&way.url)) {
            // SAFETY: an ordinary call on the main thread.
            unsafe { self.web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        }
    }
}

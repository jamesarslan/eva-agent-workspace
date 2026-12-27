//! The app itself: one window with Eva's own pages, the menu bar item, and what a click on a
//! notification does. Everything that takes time runs beside the main thread.
use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode};
use std::rc::Rc;
use std::time::Duration;

use dispatch2::DispatchQueue;
use eva_app::computers::{self, Asks, Computer};
use eva_app::found::{Fit, Found, Mac};
use eva_app::home::{self, Address};
use eva_app::links::{self, Goes};
use eva_app::menu::{self, State, Waiting};
use eva_app::start::{self, Does, Page, Press};
use eva_app::{notice, programs, voice};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::*;
use objc2_foundation::*;
use objc2_user_notifications::*;
use objc2_web_kit::*;

use super::listen::{origin_of, Listens};
use super::visits::Visit;
use super::{files, menus, notify};

/// Where the web page has the permissions and the first steps.
const FIRST_STEPS: &str = "#/first-steps";
const ZOOM: &str = "pageZoom";

pub(super) struct Parts {
    pub(super) data: PathBuf,
    own: PathBuf,
    test_id: String,
    pub(super) address: RefCell<Address>,
    found: RefCell<Option<(Found, Fit)>>,
    window: OnceCell<Retained<NSWindow>>,
    web: OnceCell<Retained<WKWebView>>,
    bar: OnceCell<Retained<NSStatusItem>>,
    /// Windows that a page of Eva has opened.
    more: RefCell<Vec<Retained<NSWindow>>>,
    /// The first start, or what is wrong. `None` while Eva's own pages stand in the window.
    page: RefCell<Option<Page>>,
    /// The page of Eva that comes as soon as she answers.
    next: RefCell<Option<String>>,
    child: RefCell<Option<Child>>,
    state: Cell<State>,
    waiting: RefCell<Vec<Waiting>>,
    /// The saved computers whose Eva can be opened here.
    pub(super) computers: RefCell<Vec<Computer>>,
    /// The windows that show one.
    pub(super) visits: RefCell<Vec<Rc<Visit>>>,
    /// Whether the computer that was open last had its turn.
    pub(super) opened_last: Cell<bool>,
    /// The page that listens.
    pub(super) listens: Listens,
}

thread_local! {
    static APP: OnceCell<Retained<App>> = const { OnceCell::new() };
}

/// Only on the main thread there is an app.
pub(super) fn with_app(then: impl FnOnce(&App)) {
    APP.with(|app| app.get().map(|app| then(app)).unwrap_or(()));
}

/// Come back to the main thread with the result of something slow.
pub(super) fn on_main(then: impl FnOnce(&App) + Send + 'static) {
    DispatchQueue::main().exec_async(move || with_app(then));
}

pub fn open(id: String) -> ExitCode {
    let main = MainThreadMarker::new().expect("the app starts on the main thread");
    let started = std::env::current_exe().and_then(|file| file.canonicalize());
    let own = started.ok().and_then(|file| file.parent().map(PathBuf::from));
    let Some(own) = own else {
        eprintln!("Eva could not find her own folder.");
        return ExitCode::FAILURE;
    };
    let data = match home::data_folder(&id, std::env::var_os("EVA_HOME").as_deref(), &eva_setup::RealHost) {
        Ok(data) => data,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    let delegate = App::new(main, Parts {
        address: RefCell::new(Address::of(&data)),
        data,
        own,
        test_id: id,
        found: RefCell::default(),
        window: OnceCell::new(),
        web: OnceCell::new(),
        bar: OnceCell::new(),
        more: RefCell::default(),
        page: RefCell::new(Some(starting())),
        next: RefCell::default(),
        child: RefCell::default(),
        state: Cell::new(State::Starting),
        waiting: RefCell::default(),
        computers: RefCell::default(),
        visits: RefCell::default(),
        opened_last: Cell::default(),
        listens: Listens::default(),
    });
    app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // Before the app runs, or the click that opened it is lost.
    UNUserNotificationCenter::currentNotificationCenter().setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    notify::offer_open();
    menus::main_menu(&app, main, &delegate, ProtocolObject::from_ref(&*delegate));
    APP.with(|slot| slot.set(delegate).ok());
    app.run();
    ExitCode::SUCCESS
}

fn starting() -> Page {
    Page { title: "Eva".into(), text: "Starting...".into(), ..Page::default() }
}

pub(super) fn string(text: &str) -> Retained<NSString> {
    NSString::from_str(text)
}

fn url_of(action: &WKNavigationAction) -> String {
    // SAFETY: plain getters of an object that WebKit just handed over.
    unsafe { action.request() }.URL().and_then(|url| url.absoluteString()).map(|url| url.to_string()).unwrap_or_default()
}

pub(super) fn open_outside(url: &str) {
    if let Some(url) = NSURL::URLWithString(&string(url)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "EvaApp"]
    #[ivars = Parts]
    pub(super) struct App;

    unsafe impl NSObjectProtocol for App {}

    unsafe impl NSApplicationDelegate for App {
        #[unsafe(method(applicationDidFinishLaunching:))]
        fn launched(&self, _: &NSNotification) {
            self.build();
            self.watch_presses();
            self.look();
            self.watch();
        }

        #[unsafe(method(applicationDidBecomeActive:))]
        fn in_front(&self, _: &NSNotification) {
            self.look_at_microphone();
        }

        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn reopened(&self, _: &NSApplication, _: bool) -> bool {
            self.show();
            true
        }

        #[unsafe(method(applicationShouldTerminateAfterLastWindowClosed:))]
        fn stays(&self, _: &NSApplication) -> bool {
            false
        }

        #[unsafe(method(applicationSupportsSecureRestorableState:))]
        fn restores_safely(&self, _: &NSApplication) -> bool {
            true
        }

        #[unsafe(method(applicationWillTerminate:))]
        fn ends(&self, _: &NSNotification) {
            if let Some(child) = self.ivars().child.take() {
                stop(child);
            }
        }
    }

    unsafe impl NSWindowDelegate for App {
        #[unsafe(method(windowWillClose:))]
        fn closes(&self, note: &NSNotification) {
            let closed = note.object().and_then(|window| window.downcast::<NSWindow>().ok());
            self.ivars().more.borrow_mut().retain(|window| Some(window) != closed.as_ref());
            if let Some(closed) = closed {
                self.window_goes(&closed, self.ivars().window.get() == Some(&closed));
                self.visit_ends(&closed);
            }
        }
    }

    unsafe impl NSMenuDelegate for App {
        #[unsafe(method(menuNeedsUpdate:))]
        fn fill(&self, menu: &NSMenu) {
            let parts = self.ivars();
            if menu.title().to_string() == menus::COMPUTERS {
                return menus::fill_computers(menu, self, &parts.computers.borrow());
            }
            let paused = notice::paused_until(&parts.data, notice::now()).is_some();
            menus::fill(menu, self, ProtocolObject::from_ref(self), parts.state.get(), &parts.address.borrow(), &parts.waiting.borrow(), paused);
        }
    }

    unsafe impl UNUserNotificationCenterDelegate for App {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn shows(&self, _: &UNUserNotificationCenter, _: &UNNotification, done: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
            done.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
        }

        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn pressed(&self, _: &UNUserNotificationCenter, response: &UNNotificationResponse, done: &block2::DynBlock<dyn Fn()>) {
            // SAFETY: a plain getter, `retain` semantics are those of an ordinary method.
            let dismissed = response.actionIdentifier().isEqualToString(unsafe { UNNotificationDismissActionIdentifier });
            let link = response.notification().request().content().userInfo().objectForKey(&string(notify::LINK));
            let link = link.and_then(|link| link.downcast::<NSString>().ok()).map(|link| link.to_string()).unwrap_or_default();
            done.call(());
            if !dismissed {
                on_main(move |app| {
                    let page = links::page(&link, &app.ivars().address.borrow()).map(str::to_owned);
                    app.go(page);
                });
            }
        }
    }

    unsafe impl WKScriptMessageHandler for App {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn said(&self, _: &WKUserContentController, message: &WKScriptMessage) {
            // The web pages see that this handler is there and so know that they are in the app.
            // SAFETY: plain getters of an object that WebKit just handed over.
            let (frame, web, body, name) = unsafe { (message.frameInfo(), message.webView(), message.body(), message.name()) };
            // SAFETY: as above.
            let (main, origin) = unsafe { (frame.isMainFrame(), frame.securityOrigin()) };
            let Some(web) = web.filter(|_| main) else { return };
            let text = body.downcast::<NSString>().map(|text| text.to_string()).unwrap_or_default();
            if name.to_string() == voice::HANDLER {
                if origin_of(&origin) == self.address_of(&web).origin() {
                    if let Ok(says) = serde_json::from_str(&text) {
                        self.page_says(&web, says);
                    }
                }
                return;
            }
            // SAFETY: as above.
            let own_page = unsafe { origin.host() }.is_empty();
            if let Some(visit) = self.visit_of(&web) {
                return self.said_there(&visit, own_page, &text);
            }
            let parts = self.ivars();
            let first_page = parts.page.borrow().is_some();
            if own_page && first_page {
                if let Ok(press) = serde_json::from_str(&text) {
                    self.press(press);
                }
            } else if !first_page && origin_of(&origin) == parts.address.borrow().origin() {
                if let Ok(Asks { open }) = serde_json::from_str(&text) {
                    self.open_named(&open);
                }
            }
        }
    }

    unsafe impl WKNavigationDelegate for App {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn may_go(&self, web: &WKWebView, action: &WKNavigationAction, answer: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>) {
            // SAFETY: plain getters of an object that WebKit just handed over.
            let (saves, frame) = unsafe { (action.shouldPerformDownload(), action.targetFrame()) };
            // SAFETY: as above.
            let in_a_frame = frame.is_some_and(|frame| !unsafe { frame.isMainFrame() });
            let url = url_of(action);
            let goes = links::goes(&url, &self.address_of(web));
            answer.call((match goes {
                Goes::Inside if saves => WKNavigationActionPolicy::Download,
                Goes::Inside => WKNavigationActionPolicy::Allow,
                _ if in_a_frame => WKNavigationActionPolicy::Allow,
                Goes::Outside => {
                    open_outside(&url);
                    WKNavigationActionPolicy::Cancel
                }
                Goes::Nowhere => WKNavigationActionPolicy::Cancel,
            },));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn may_show(&self, _: &WKWebView, response: &WKNavigationResponse, answer: &block2::DynBlock<dyn Fn(WKNavigationResponsePolicy)>) {
            // SAFETY: plain getters of an object that WebKit just handed over.
            let (shows, response) = unsafe { (response.canShowMIMEType(), response.response()) };
            let attached = response.downcast::<NSHTTPURLResponse>().ok()
                .and_then(|response| response.valueForHTTPHeaderField(&string("Content-Disposition")))
                .is_some_and(|how| how.to_string().to_ascii_lowercase().starts_with("attachment"));
            answer.call((if shows && !attached { WKNavigationResponsePolicy::Allow } else { WKNavigationResponsePolicy::Download },));
        }

        #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
        fn link_saves(&self, _: &WKWebView, _: &WKNavigationAction, download: &WKDownload) {
            // SAFETY: the delegate lives as long as the app.
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
        fn page_saves(&self, _: &WKWebView, _: &WKNavigationResponse, download: &WKDownload) {
            // SAFETY: as above.
            unsafe { download.setDelegate(Some(ProtocolObject::from_ref(self))) };
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn another_page(&self, web: &WKWebView, _: Option<&WKNavigation>) {
            self.end_takes(web);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, web: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            // A page that turned into a download or went to the browser is no failure.
            let network = error.domain().to_string() == "NSURLErrorDomain" && error.code() != NSURLErrorCancelled;
            if !network {
                return;
            }
            if let Some(visit) = self.visit_of(web) {
                self.lost(&visit);
            } else if self.ivars().web.get().is_some_and(|main| std::ptr::eq(&**main, web)) {
                self.put(start::stopped("Eva does not answer", "She may be restarting."));
            }
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn crashed(&self, web: &WKWebView) {
            self.end_takes(web);
            if let Some(visit) = self.visit_of(web) {
                return self.connect(&visit, false);
            }
            // SAFETY: an ordinary call on the main thread.
            unsafe { web.reload() };
        }
    }

    unsafe impl WKDownloadDelegate for App {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn where_to(&self, _: &WKDownload, _: &NSURLResponse, name: &NSString, answer: &block2::DynBlock<dyn Fn(*mut NSURL)>) {
            let place = files::save(self.mtm(), &name.to_string());
            answer.call((place.as_deref().map_or(std::ptr::null_mut(), |place| std::ptr::from_ref(place).cast_mut()),));
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn not_saved(&self, _: &WKDownload, error: &NSError, _: Option<&NSData>) {
            if error.code() != NSURLErrorCancelled {
                files::say(self.mtm(), "Eva could not save the file", &error.localizedDescription().to_string());
            }
        }
    }

    unsafe impl WKUIDelegate for App {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn new_window(&self, web: &WKWebView, config: &WKWebViewConfiguration, action: &WKNavigationAction, _: &WKWindowFeatures) -> Option<Retained<WKWebView>> {
            let url = url_of(action);
            let goes = links::goes(&url, &self.address_of(web));
            match goes {
                // Another window would not be signed in there.
                Goes::Inside if self.visit_of(web).is_some() => {
                    // SAFETY: ordinary calls on the main thread.
                    unsafe { web.loadRequest(&action.request()) };
                    None
                }
                Goes::Inside if !url.starts_with("about:") => {
                    let (window, web) = self.window(config);
                    window.cascadeTopLeftFromPoint(NSPoint::new(40.0, 40.0));
                    window.makeKeyAndOrderFront(None);
                    self.ivars().more.borrow_mut().push(window);
                    Some(web)
                }
                Goes::Outside => {
                    open_outside(&url);
                    None
                }
                _ => None,
            }
        }

        #[unsafe(method(webViewDidClose:))]
        fn page_closes(&self, web: &WKWebView) {
            if let Some(window) = web.window() {
                window.close();
            }
        }

        #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn alert(&self, _: &WKWebView, said: &NSString, _: &WKFrameInfo, done: &block2::DynBlock<dyn Fn()>) {
            files::say(self.mtm(), "Eva", &said.to_string());
            done.call(());
        }

        #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
        fn confirm(&self, _: &WKWebView, said: &NSString, _: &WKFrameInfo, answer: &block2::DynBlock<dyn Fn(Bool)>) {
            answer.call((Bool::new(files::confirm(self.mtm(), &said.to_string())),));
        }

        #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
        fn prompt(&self, _: &WKWebView, said: &NSString, start: Option<&NSString>, _: &WKFrameInfo, answer: &block2::DynBlock<dyn Fn(*mut NSString)>) {
            let text = files::prompt(self.mtm(), &said.to_string(), &start.map(ToString::to_string).unwrap_or_default());
            answer.call((text.as_deref().map_or(std::ptr::null_mut(), |text| std::ptr::from_ref(text).cast_mut()),));
        }

        #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
        fn choose(&self, _: &WKWebView, wants: &WKOpenPanelParameters, _: &WKFrameInfo, answer: &block2::DynBlock<dyn Fn(*mut NSArray<NSURL>)>) {
            // SAFETY: plain getters of an object that WebKit just handed over.
            let (several, folders) = unsafe { (wants.allowsMultipleSelection(), wants.allowsDirectories()) };
            let chosen = files::choose(self.mtm(), several, folders);
            answer.call((chosen.as_deref().map_or(std::ptr::null_mut(), |chosen| std::ptr::from_ref(chosen).cast_mut()),));
        }

        /// Only the microphone, and only after a press in this window. Nobody gets the camera.
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn listen(&self, web: &WKWebView, origin: &WKSecurityOrigin, frame: &WKFrameInfo, kind: WKMediaCaptureType, answer: &block2::DynBlock<dyn Fn(WKPermissionDecision)>) {
            let may = self.may_hear(web, origin, frame, kind);
            answer.call((if may { WKPermissionDecision::Grant } else { WKPermissionDecision::Deny },));
        }
    }

    impl App {
        /// The page in a window began or ended to listen.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn changed(&self, _: Option<&NSString>, of: Option<&AnyObject>, _: Option<&NSDictionary>, _: *mut std::ffi::c_void) {
            if let Some(web) = of.and_then(|of| of.downcast_ref::<WKWebView>()) {
                self.name_window(web);
            }
        }

        #[unsafe(method(openEva:))]
        fn open_eva(&self, _: Option<&AnyObject>) {
            self.go(None);
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _: Option<&AnyObject>) {
            self.go(Some("#/settings".into()));
        }

        #[unsafe(method(openComputers:))]
        fn open_computers(&self, _: Option<&AnyObject>) {
            self.go(Some("#/machines".into()));
        }

        #[unsafe(method(openComputer:))]
        fn open_computer(&self, item: &NSMenuItem) {
            let address = item.representedObject().and_then(|address| address.downcast::<NSString>().ok()).map(|address| address.to_string());
            let computer = self.ivars().computers.borrow().iter().find(|computer| Some(&computer.address) == address.as_ref()).cloned();
            if let Some(computer) = computer {
                self.visit(&computer);
            }
        }

        #[unsafe(method(openWaiting:))]
        fn open_waiting(&self, item: &NSMenuItem) {
            let page = item.representedObject().and_then(|page| page.downcast::<NSString>().ok());
            self.go(page.map(|page| page.to_string()));
        }

        #[unsafe(method(pauseNotices:))]
        fn pause_notices(&self, _: Option<&AnyObject>) {
            let (data, now) = (&self.ivars().data, notice::now());
            if notice::paused_until(data, now).is_some() {
                notice::go_on(data);
            } else if let Err(why) = notice::pause(data, now) {
                files::say(self.mtm(), "Eva could not pause notifications", &why.to_string());
            }
        }

        #[unsafe(method(useInTerminal:))]
        fn use_in_terminal(&self, _: Option<&AnyObject>) {
            let host = self.host();
            let folder = eva_setup::SetupHost::home_dir(&host).join(".local/bin");
            let (title, text) = if programs::moves_away(&self.ivars().own) && !host.is_test() {
                ("Move Eva into Applications first".into(), String::new())
            } else {
                match programs::link(&self.ivars().own, &folder) {
                    Ok(kept) if kept.is_empty() => ("The terminal knows eva".into(), format!("The links are in {}. If the terminal does not find eva, add this folder to its PATH.", folder.display())),
                    Ok(kept) => ("The terminal has programs of its own".into(), format!("In {} these stay as they are: {}.", folder.display(), kept.join(", "))),
                    Err(why) => ("Eva could not make the links".to_owned(), why.to_string()),
                }
            };
            files::say(self.mtm(), &title, &text);
        }

        #[unsafe(method(reloadPage:))]
        fn reload_page(&self, _: Option<&AnyObject>) {
            if let Some(visit) = self.visit_in_front() {
                return self.connect(&visit, false);
            }
            if self.ivars().page.borrow().is_none() {
                self.load(None);
            }
        }

        #[unsafe(method(actualSize:))]
        fn actual_size(&self, _: Option<&AnyObject>) {
            self.zoom(|_| 1.0);
        }

        #[unsafe(method(zoomIn:))]
        fn zoom_in(&self, _: Option<&AnyObject>) {
            self.zoom(|now| now + 0.1);
        }

        #[unsafe(method(zoomOut:))]
        fn zoom_out(&self, _: Option<&AnyObject>) {
            self.zoom(|now| now - 0.1);
        }
    }
);

impl App {
    fn new(main: MainThreadMarker, parts: Parts) -> Retained<Self> {
        let this = Self::alloc(main).set_ivars(parts);
        // SAFETY: `init` of NSObject.
        unsafe { msg_send![super(this), init] }
    }

    fn host(&self) -> Mac {
        Mac::for_app(&self.ivars().test_id, &self.ivars().data)
    }

    pub(super) fn window(&self, config: &WKWebViewConfiguration) -> (Retained<NSWindow>, Retained<WKWebView>) {
        let main = self.mtm();
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1180.0, 780.0));
        let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Miniaturizable | NSWindowStyleMask::Resizable;
        // SAFETY: main thread, and the window is kept and never released by closing it.
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(main), frame, style, NSBackingStoreType::Buffered, false);
            window.setReleasedWhenClosed(false);
            window.setTitle(&string("Eva"));
            window.setTabbingMode(NSWindowTabbingMode::Disallowed);
            window.setContentMinSize(NSSize::new(380.0, 480.0));
            window.setDelegate(Some(ProtocolObject::from_ref(self)));
            let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(main), frame, config);
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(self)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(self)));
            web.setAllowsBackForwardNavigationGestures(true);
            web.setUnderPageBackgroundColor(Some(&NSColor::windowBackgroundColor()));
            window.setContentView(Some(&web));
            window.makeFirstResponder(Some(&web));
            self.watch_capture(&web);
            (window, web)
        }
    }

    fn build(&self) {
        let (parts, main) = (self.ivars(), self.mtm());
        // SAFETY: main thread; the delegate lives as long as the app.
        let config = unsafe {
            let config = WKWebViewConfiguration::new(main);
            config.preferences().setElementFullscreenEnabled(true);
            for name in ["eva", voice::HANDLER] {
                config.userContentController().addScriptMessageHandler_name(ProtocolObject::from_ref(self), &string(name));
            }
            config
        };
        let (window, web) = self.window(&config);
        window.center();
        window.setFrameAutosaveName(&string("eva"));
        self.kept_zoom(&web);
        let _ = (parts.window.set(window), parts.web.set(web));
        self.put(starting());
        self.show();

        let item = menus::bar_item(main);
        let menu = NSMenu::new(main);
        menu.setDelegate(Some(ProtocolObject::from_ref(self)));
        item.setMenu(Some(&menu));
        let _ = parts.bar.set(item);
    }

    fn show(&self) {
        if let Some(window) = self.ivars().window.get() {
            window.makeKeyAndOrderFront(None);
        }
    }

    /// Put a page of the app itself into the window.
    fn put(&self, page: Page) {
        self.ivars().page.replace(Some(page));
        if let Some(web) = self.ivars().web.get() {
            load_own_page(web);
        }
    }

    fn run_script(&self, script: &str) {
        if let Some(web) = self.ivars().web.get() {
            run_in(web, script);
        }
    }

    /// Open Eva in the window, signed in.
    fn load(&self, page: Option<String>) {
        let parts = self.ivars();
        let (Some(web), address) = (parts.web.get(), parts.address.borrow()) else { return };
        let Some(token) = home::token(&parts.data) else {
            drop(address);
            return self.put(start::stopped("Eva has no sign-in here", "eva setup in the terminal makes one."));
        };
        parts.page.replace(None);
        // SAFETY: main thread; the script is bound to this address.
        unsafe {
            let scripts = web.configuration().userContentController();
            scripts.removeAllUserScripts();
            let sign_in = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(self.mtm()), &string(&home::sign_in_script(&address, &token)), WKUserScriptInjectionTime::AtDocumentStart, true,
            );
            scripts.addUserScript(&sign_in);
            let now = web.URL().and_then(|url| url.absoluteString()).map(|url| url.to_string()).unwrap_or_default();
            if page.is_none() && links::goes(&now, &address) == Goes::Inside && now.starts_with("http") {
                web.reload();
            } else if let Some(url) = NSURL::URLWithString(&string(&format!("{}/{}", address.origin(), page.unwrap_or_default()))) {
                web.loadRequest(&NSURLRequest::requestWithURL(&url));
            }
        }
    }

    /// Bring the window to the front, at a page of Eva when one is given.
    fn go(&self, page: Option<String>) {
        let parts = self.ivars();
        self.show();
        self.come_forward();
        let own_page = parts.page.borrow().is_some();
        match page {
            Some(page) if !own_page => self.run_script(&links::go_script(&page)),
            Some(page) => {
                parts.next.replace(Some(page));
            }
            None => {}
        }
        // Something was wrong before. An open question of the first start stays.
        let failed = parts.page.borrow().as_ref().is_some_and(|page| page.main.is_some_and(|main| main.label == "Try again"));
        if failed || (!own_page && parts.state.get() == State::Stopped) {
            self.bring_up();
        }
    }

    pub(super) fn come_forward(&self) {
        #[allow(deprecated, reason = "its successor needs macOS 14")]
        NSApplication::sharedApplication(self.mtm()).activateIgnoringOtherApps(true);
    }

    pub(super) fn kept_zoom(&self, web: &WKWebView) {
        let zoom = NSUserDefaults::standardUserDefaults().doubleForKey(&string(ZOOM));
        if (0.5..=3.0).contains(&zoom) {
            // SAFETY: a plain setter.
            unsafe { web.setPageZoom(zoom) };
        }
    }

    fn zoom(&self, to: impl Fn(f64) -> f64) {
        let front = self.visit_in_front();
        let Some(web) = front.as_ref().map(|visit| &visit.web).or(self.ivars().web.get()) else { return };
        // SAFETY: plain getter and setter.
        unsafe {
            let zoom = to(web.pageZoom()).clamp(0.5, 3.0);
            web.setPageZoom(zoom);
            NSUserDefaults::standardUserDefaults().setDouble_forKey(zoom, &string(ZOOM));
        }
    }

    /// What is on this Mac, and which page that makes.
    fn look(&self) {
        let (host, data, own) = (self.host(), self.ivars().data.clone(), self.ivars().own.clone());
        std::thread::spawn(move || {
            let address = Address::of(&data);
            let found = Found::look(&host, &data, &address, &own);
            let fit = found.fit(&host, &own);
            let must_move = programs::moves_away(&own) && !host.is_test();
            let new_here = !eva_notify::app::remembered(&data);
            let page = start::first(&data, &own, &found, &fit, new_here, must_move);
            on_main(move |app| {
                app.ivars().found.replace(Some((found, fit)));
                match page {
                    Some(page) => app.put(page),
                    None => app.bring_up(),
                }
            });
        });
    }

    fn press(&self, press: Press) {
        let parts = self.ivars();
        let (host, data, own) = (self.host(), parts.data.clone(), parts.own.clone());
        let found = parts.found.borrow().clone();
        match press.does {
            Does::Ready => {
                if let Some(page) = parts.page.borrow().as_ref() {
                    self.run_script(&format!("show({})", serde_json::to_string(page).unwrap_or_default()));
                }
            }
            Does::Start => {}
            Does::Quit => NSApplication::sharedApplication(self.mtm()).terminate(None),
            Does::Open => self.bring_up(),
            Does::Move => {
                self.put(Page { title: "Moving Eva".into(), text: "One moment...".into(), ..Page::default() });
                std::thread::spawn(move || {
                    let moved = programs::app_folder(&own).ok_or_else(|| "The app folder is not complete.".to_owned())
                        .and_then(|app| programs::place(&app, &programs::applications(&eva_setup::SetupHost::home_dir(&host)), &to_trash));
                    on_main(move |app| match moved.and_then(|there| open_after(&there)) {
                        Ok(()) => NSApplication::sharedApplication(app.mtm()).terminate(None),
                        Err(why) => app.put(start::stopped("Eva could not move herself", &format!("{why} Drag Eva into Applications and open it there."))),
                    });
                });
            }
            Does::SetUp | Does::Update => {
                let Some((found, fit)) = found else { return };
                let words = if press.does == Does::SetUp { "Setting up Eva" } else { "Updating Eva" };
                self.put(Page { title: words.into(), text: "One moment...".into(), ..Page::default() });
                std::thread::spawn(move || {
                    let done = match press.does {
                        Does::SetUp => start::set_up(&host, &data, &own, &found, press),
                        _ => start::update(&host, &data, &own, &found, &fit),
                    };
                    on_main(move |app| match done {
                        Ok(()) => app.bring_up(),
                        Err(why) => app.put(start::stopped("That did not work", &why)),
                    });
                });
            }
        }
    }

    /// Start Eva when she does not run, then open her pages.
    fn bring_up(&self) {
        let parts = self.ivars();
        self.put(starting());
        parts.state.set(State::Starting);
        let (host, data, own) = (self.host(), parts.data.clone(), parts.own.clone());
        std::thread::spawn(move || {
            let address = Address::of(&data);
            let came = start::bring_up(&host, &data, &own, &address);
            let new_here = !eva_notify::app::remembered(&data);
            if came.is_ok() {
                let _ = eva_notify::app::remember(&data, &own.join("eva-app"));
            }
            on_main(move |app| {
                let parts = app.ivars();
                parts.address.replace(address);
                match came {
                    Ok(child) => {
                        parts.state.set(State::Running);
                        if child.is_some() {
                            parts.child.replace(child);
                        }
                        let page = parts.next.take().or_else(|| new_here.then(|| FIRST_STEPS.into()));
                        app.load(page);
                        app.visit_last();
                    }
                    Err(why) => {
                        parts.state.set(State::Stopped);
                        app.put(start::stopped("Eva did not start", &why));
                    }
                }
            });
        });
    }

    /// Ask every few seconds how Eva is and what waits.
    fn watch(&self) {
        let data = self.ivars().data.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(4));
            let address = Address::of(&data);
            let runs = home::version_running(&address).is_some();
            let token = home::token(&data).filter(|_| runs);
            let said = token.as_ref().and_then(|token| home::get(&address, token, "/api/this-computer/waiting"));
            let computers = token.as_ref().and_then(|token| computers::saved(&address, token));
            on_main(move |app| {
                let parts = app.ivars();
                if let Some(computers) = computers {
                    app.computers_are(computers);
                }
                if parts.state.get() != State::Starting {
                    parts.state.set(if runs { State::Running } else { State::Stopped });
                }
                let waiting = said.map(|said| menu::waiting(&said)).unwrap_or_default();
                if let Some(button) = parts.bar.get().and_then(|bar| bar.button(app.mtm())) {
                    button.setTitle(&string(&if waiting.is_empty() { String::new() } else { format!(" {}", waiting.len()) }));
                }
                parts.waiting.replace(waiting);
            });
        });
    }
}

/// The app's own page. It asks for its words when it is there.
pub(super) fn load_own_page(web: &WKWebView) {
    let page = include_str!("../../assets/start.html")
        .replace("/*TOKENS*/", include_str!("../../../eva-web/web/css/tokens.css"))
        .replace("<!--MARK-->", include_str!("../../../../brand/eva-app-dark.svg"));
    // SAFETY: an ordinary call on the main thread.
    unsafe { web.loadHTMLString_baseURL(&string(&page), None) };
}

pub(super) fn run_in(web: &WKWebView, script: &str) {
    // SAFETY: as above.
    unsafe { web.evaluateJavaScript_completionHandler(&string(script), None) };
}

/// Ask her to end, so that running work is closed in order. After five seconds it is over.
fn stop(mut child: Child) {
    let _ = Command::new("/bin/kill").args(["-TERM", &child.id().to_string()]).status();
    for _ in 0..50 {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn to_trash(app: &std::path::Path) -> Result<(), String> {
    let place = NSURL::fileURLWithPath(&string(&app.to_string_lossy()));
    NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&place, None).map_err(|error| error.localizedDescription().to_string())
}

/// The moved app waits for this one to end, because only one Eva runs at a time.
fn open_after(app: &std::path::Path) -> Result<(), String> {
    Command::new(app.join("Contents/MacOS/eva-app")).arg("open").spawn().map(|_| ()).map_err(|why| why.to_string())
}

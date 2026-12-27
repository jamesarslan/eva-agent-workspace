//! The menus at the top of the screen and the small one of the menu bar item.
use eva_app::computers::Computer;
use eva_app::home::Address;
use eva_app::menu::{status, State, Waiting};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{sel, AnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSEventModifierFlags, NSImage, NSImageNameStatusAvailable, NSImageNameStatusNone, NSImageNameStatusUnavailable, NSMenu,
    NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSData, NSSize, NSString};

/// The title of the menu with the other computers, by which its delegate knows it.
pub const COMPUTERS: &str = "Computers";

/// Add a line. Without a target the window in front answers, as for copy and paste.
fn line(menu: &NSMenu, title: &str, action: Option<Sel>, key: &str, target: Option<&AnyObject>) -> Retained<NSMenuItem> {
    let main = menu.mtm();
    // SAFETY: every selector here is one of AppKit, WebKit or the delegate, and takes the sender.
    let item = unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(main), &NSString::from_str(title), action, &NSString::from_str(key));
        item.setTarget(target);
        item
    };
    menu.addItem(&item);
    item
}

fn rule(menu: &NSMenu) {
    menu.addItem(&NSMenuItem::separatorItem(menu.mtm()));
}

fn part(bar: &NSMenu, title: &str) -> Retained<NSMenu> {
    let main = bar.mtm();
    let menu = NSMenu::initWithTitle(NSMenu::alloc(main), &NSString::from_str(title));
    line(bar, title, None, "", None).setSubmenu(Some(&menu));
    menu
}

/// A menu that its delegate writes each time it opens.
fn computers(menu: &NSMenu, delegate: &ProtocolObject<dyn NSMenuDelegate>) {
    part(menu, COMPUTERS).setDelegate(Some(delegate));
}

/// The Eva of this Mac and those of the saved computers, with what is known of each. Nobody is
/// asked while the menu opens.
pub fn fill_computers(menu: &NSMenu, own: &AnyObject, saved: &[Computer]) {
    menu.removeAllItems();
    line(menu, "This Mac", Some(sel!(openEva:)), "", Some(own));
    for computer in saved {
        let item = line(menu, &computer.line(), Some(sel!(openComputer:)), "", Some(own));
        // SAFETY: names of AppKit, and a string that `openComputer:` reads back as one.
        unsafe {
            item.setRepresentedObject(Some(&NSString::from_str(&computer.address)));
            item.setImage(NSImage::imageNamed(match computer.answers {
                Some(true) => NSImageNameStatusAvailable,
                Some(false) => NSImageNameStatusUnavailable,
                None => NSImageNameStatusNone,
            }).as_deref());
        }
    }
    rule(menu);
    line(menu, "Add or change…", Some(sel!(openComputers:)), "", Some(own));
}

pub fn main_menu(app: &NSApplication, main: MainThreadMarker, own: &AnyObject, delegate: &ProtocolObject<dyn NSMenuDelegate>) {
    let (own, option) = (Some(own), NSEventModifierFlags::Command | NSEventModifierFlags::Option);
    let bar = NSMenu::new(main);

    let eva = part(&bar, "Eva");
    line(&eva, "About Eva", Some(sel!(orderFrontStandardAboutPanel:)), "", None);
    rule(&eva);
    line(&eva, "Settings…", Some(sel!(openSettings:)), ",", own);
    line(&eva, "Use eva in the Terminal", Some(sel!(useInTerminal:)), "", own);
    rule(&eva);
    line(&eva, "Hide Eva", Some(sel!(hide:)), "h", None);
    line(&eva, "Hide Others", Some(sel!(hideOtherApplications:)), "h", None).setKeyEquivalentModifierMask(option);
    line(&eva, "Show All", Some(sel!(unhideAllApplications:)), "", None);
    rule(&eva);
    line(&eva, "Quit Eva", Some(sel!(terminate:)), "q", None);

    let edit = part(&bar, "Edit");
    line(&edit, "Undo", Some(sel!(undo:)), "z", None);
    line(&edit, "Redo", Some(sel!(redo:)), "Z", None);
    rule(&edit);
    line(&edit, "Cut", Some(sel!(cut:)), "x", None);
    line(&edit, "Copy", Some(sel!(copy:)), "c", None);
    line(&edit, "Paste", Some(sel!(paste:)), "v", None);
    line(&edit, "Paste and Match Style", Some(sel!(pasteAsPlainText:)), "V", None).setKeyEquivalentModifierMask(option);
    line(&edit, "Delete", Some(sel!(delete:)), "", None);
    line(&edit, "Select All", Some(sel!(selectAll:)), "a", None);

    let view = part(&bar, "View");
    line(&view, "Reload", Some(sel!(reloadPage:)), "r", own);
    rule(&view);
    line(&view, "Back", Some(sel!(goBack:)), "[", None);
    line(&view, "Forward", Some(sel!(goForward:)), "]", None);
    rule(&view);
    line(&view, "Actual Size", Some(sel!(actualSize:)), "0", own);
    line(&view, "Zoom In", Some(sel!(zoomIn:)), "+", own);
    line(&view, "Zoom Out", Some(sel!(zoomOut:)), "-", own);
    rule(&view);
    line(&view, "Enter Full Screen", Some(sel!(toggleFullScreen:)), "f", None)
        .setKeyEquivalentModifierMask(NSEventModifierFlags::Command | NSEventModifierFlags::Control);

    let window = part(&bar, "Window");
    line(&window, "Minimize", Some(sel!(performMiniaturize:)), "m", None);
    line(&window, "Zoom", Some(sel!(performZoom:)), "", None);
    line(&window, "Close", Some(sel!(performClose:)), "w", None);
    rule(&window);
    line(&window, "Open Eva", Some(sel!(openEva:)), "1", own);
    computers(&window, delegate);
    app.setWindowsMenu(Some(&window));
    app.setMainMenu(Some(&bar));
}

pub fn bar_item(main: MainThreadMarker) -> Retained<NSStatusItem> {
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    let mark = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(include_bytes!("../../assets/menu-bar.png")));
    if let (Some(button), Some(mark)) = (item.button(main), mark) {
        mark.setSize(NSSize::new(18.0, 18.0));
        mark.setTemplate(true);
        button.setImage(Some(&mark));
        button.setToolTip(Some(&NSString::from_str("Eva")));
    }
    item
}

/// Written new each time it opens.
pub fn fill(menu: &NSMenu, own: &AnyObject, delegate: &ProtocolObject<dyn NSMenuDelegate>, state: State, address: &Address, waiting: &[Waiting], paused: bool) {
    menu.removeAllItems();
    menu.setAutoenablesItems(false);
    line(menu, &status(state, address), None, "", None).setEnabled(false);
    line(menu, "Open Eva", Some(sel!(openEva:)), "", Some(own));
    computers(menu, delegate);
    if !waiting.is_empty() {
        rule(menu);
        line(menu, "Waits for you", None, "", None).setEnabled(false);
        for one in waiting {
            let item = line(menu, &one.text, Some(sel!(openWaiting:)), "", Some(own));
            // SAFETY: a string is an object that `openWaiting:` reads back as one.
            unsafe { item.setRepresentedObject(Some(&NSString::from_str(&one.page))) };
        }
    }
    rule(menu);
    let pause = if paused { "Show notifications again" } else { "Pause notifications for an hour" };
    line(menu, pause, Some(sel!(pauseNotices:)), "", Some(own));
    rule(menu);
    line(menu, "Quit Eva", Some(sel!(terminate:)), "", None);
}

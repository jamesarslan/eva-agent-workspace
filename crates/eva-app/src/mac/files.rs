//! What a web page asks the person: a file, a place to save, a yes or a word.
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSModalResponseOK, NSOpenPanel, NSSavePanel, NSTextField};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString, NSURL};

fn text(value: &str) -> Retained<NSString> {
    NSString::from_str(value)
}

pub fn choose(main: MainThreadMarker, several: bool, folders: bool) -> Option<Retained<NSArray<NSURL>>> {
    let panel = NSOpenPanel::openPanel(main);
    panel.setAllowsMultipleSelection(several);
    panel.setCanChooseDirectories(folders);
    panel.setCanChooseFiles(true);
    (panel.runModal() == NSModalResponseOK).then(|| panel.URLs())
}

/// The place for a download. macOS has asked already when a file there is to be replaced, and
/// WebKit writes only new files, so that one goes first.
pub fn save(main: MainThreadMarker, name: &str) -> Option<Retained<NSURL>> {
    let panel = NSSavePanel::savePanel(main);
    panel.setNameFieldStringValue(&text(name));
    let place = (panel.runModal() == NSModalResponseOK).then(|| panel.URL()).flatten()?;
    if let Some(path) = place.path().map(|path| PathBuf::from(path.to_string())) {
        let _ = std::fs::remove_file(path);
    }
    Some(place)
}

fn alert(main: MainThreadMarker, title: &str, said: &str, buttons: &[&str]) -> Retained<NSAlert> {
    let alert = NSAlert::new(main);
    alert.setMessageText(&text(title));
    alert.setInformativeText(&text(said));
    for button in buttons {
        alert.addButtonWithTitle(&text(button));
    }
    alert
}

pub fn say(main: MainThreadMarker, title: &str, said: &str) {
    alert(main, title, said, &["OK"]).runModal();
}

pub fn confirm(main: MainThreadMarker, said: &str) -> bool {
    alert(main, "Eva", said, &["OK", "Cancel"]).runModal() == NSAlertFirstButtonReturn
}

pub fn prompt(main: MainThreadMarker, said: &str, start: &str) -> Option<Retained<NSString>> {
    let alert = alert(main, "Eva", said, &["OK", "Cancel"]);
    let field = NSTextField::textFieldWithString(&text(start), main);
    field.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(260.0, 24.0)));
    alert.setAccessoryView(Some(&field));
    alert.window().setInitialFirstResponder(Some(&field));
    (alert.runModal() == NSAlertFirstButtonReturn).then(|| field.stringValue())
}

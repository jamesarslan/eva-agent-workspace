//! The question before Computer Use, as an alert of the app. The button in front says no, and so
//! does every way out except the other button. That one takes only a deliberate click: the alert
//! comes while the person may be typing or clicking somewhere else.
use std::ptr::NonNull;
use std::time::Duration;

use block2::RcBlock;
use eva_app::question::Question;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertSecondButtonReturn, NSAlertStyle, NSApplication, NSApplicationActivationPolicy, NSFloatingWindowLevel, NSModalPanelRunLoopMode};
use objc2_foundation::{NSRunLoop, NSString, NSTimer};

/// Seconds in which nobody can have read the question yet.
const READ: f64 = 1.0;

pub fn ask(input: &str) -> Result<String, String> {
    let question = Question::read(input)?;
    let main = MainThreadMarker::new().ok_or("The question needs the main thread.")?;
    let late = question.answer(false);
    let seconds = question.seconds;
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(seconds));
        println!("{late}");
        std::process::exit(0);
    });
    let app = NSApplication::sharedApplication(main);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let alert = NSAlert::new(main);
    alert.setAlertStyle(NSAlertStyle::Informational);
    alert.setMessageText(&NSString::from_str(&question.title));
    alert.setInformativeText(&NSString::from_str(&question.text));
    // The first button is the one that Return presses.
    let deny = alert.addButtonWithTitle(&NSString::from_str("Deny"));
    let allow = alert.addButtonWithTitle(&NSString::from_str(&question.allow));
    allow.setKeyEquivalent(&NSString::new());
    allow.setRefusesFirstResponder(true);
    allow.setEnabled(false);
    alert.window().setInitialFirstResponder(Some(&deny));
    alert.window().setLevel(NSFloatingWindowLevel);
    let ready = RcBlock::new(move |_: NonNull<NSTimer>| allow.setEnabled(true));
    // SAFETY: the timer fires on this thread, where the button lives.
    unsafe {
        let timer = NSTimer::timerWithTimeInterval_repeats_block(READ, false, &ready);
        NSRunLoop::currentRunLoop().addTimer_forMode(&timer, NSModalPanelRunLoopMode);
    }
    #[allow(deprecated, reason = "its successor needs macOS 14")]
    app.activateIgnoringOtherApps(true);
    Ok(question.answer(alert.runModal() == NSAlertSecondButtonReturn))
}

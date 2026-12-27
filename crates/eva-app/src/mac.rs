//! One program, two uses. Opened as an app it shows the window. Started by Eva's background
//! service with one of five words it does one small thing as "Eva" and ends. The word `open` is for the
//! moment after the app has moved itself.
use std::io::Read;
use std::process::ExitCode;

use objc2_foundation::NSBundle;

mod alert;
mod ears;
mod files;
mod listen;
mod menus;
mod notify;
mod visits;
mod voice;
mod window;

pub fn run() -> ExitCode {
    // This one needs nothing of the app around it.
    if std::env::args().nth(1).is_some_and(|word| word == "hear") {
        return told(voice::hear(&input()));
    }
    let Some(id) = NSBundle::mainBundle().bundleIdentifier().map(|id| id.to_string()) else {
        eprintln!("This program belongs into the Eva app. Open Eva.app.");
        return ExitCode::FAILURE;
    };
    match std::env::args().nth(1).as_deref() {
        Some("notify") => told(notify::post(&id, &input())),
        Some("permissions") => told(voice::permissions(&input()).unwrap_or_else(|| notify::state().map(str::to_owned))),
        Some("ask-notifications") => told(notify::ask(&id).map(|()| "on".into())),
        Some("ask") => told(alert::ask(&input())),
        Some("open") => told(open_again()),
        _ => window::open(id),
    }
}

/// Open this app as soon as the one that started this program has ended.
fn open_again() -> Result<String, String> {
    let before = std::os::unix::process::parent_id();
    while std::os::unix::process::parent_id() == before {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let own = std::env::current_exe().ok().and_then(|file| file.parent().and_then(eva_app::programs::app_folder));
    let app = own.ok_or("The app folder is not complete.")?;
    std::process::Command::new("/usr/bin/open").arg(app).status().map(|_| "opened".into()).map_err(|why| why.to_string())
}

fn input() -> String {
    let mut text = String::new();
    let _ = std::io::stdin().take(64 * 1024).read_to_string(&mut text);
    text
}

/// The service reads one line and whether it worked.
fn told(answer: Result<String, String>) -> ExitCode {
    let (text, code) = match answer {
        Ok(text) => (text, ExitCode::SUCCESS),
        Err(text) => (text, ExitCode::FAILURE),
    };
    println!("{text}");
    code
}

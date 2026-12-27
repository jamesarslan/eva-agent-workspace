//! The Eva app for the Mac. The library beside it decides, this program draws the window, the
//! menus and the notifications with the frameworks of macOS.
#![cfg_attr(not(target_os = "macos"), forbid(unsafe_code))]

#[cfg(target_os = "macos")]
mod mac;

fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).is_some_and(|word| word == "--version") {
        println!("eva-app {}", eva_app::VERSION);
        return std::process::ExitCode::SUCCESS;
    }
    #[cfg(target_os = "macos")]
    return mac::run();
    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("This is the Eva app for the Mac. On this computer, run eva open --app.");
        std::process::ExitCode::FAILURE
    }
}

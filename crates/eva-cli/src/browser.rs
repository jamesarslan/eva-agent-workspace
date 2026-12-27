//! The person's own browser.

use crate::program_lookup;
use std::process::{Command, Stdio};

/// An address as it may stand in a message: without a one-time link to Eva and without what a
/// sign-in carries along.
pub(crate) fn plain(url: &str) -> &str {
    let url = url.split_once("#pair=").map_or(url, |(base, _)| base);
    url.split_once('?').map_or(url, |(base, _)| base)
}

/// Whether a window can open here. Without a desktop `xdg-open` would start a browser of the
/// terminal, in the middle of the conversation.
#[cfg(not(test))]
pub(crate) fn has_desktop() -> bool {
    cfg!(any(target_os = "macos", windows))
        || ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

pub(crate) fn show(url: &str) -> Result<(), String> {
    let shown = plain(url);
    let (program, args): (&str, Vec<&str>) = if cfg!(windows) {
        // Not through `cmd`, which would read the rest of an address after `&` as a command.
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else {
        ("xdg-open", vec![url])
    };
    let exe = program_lookup::find_program(program)
        .ok_or_else(|| format!("Could not find browser launcher '{program}' on PATH. Open {shown} manually."))?;
    let mut command = Command::new(&exe);
    command.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let status = command.status().map_err(|e| format!("Could not launch default browser via '{program}': {e}"))?;
    if status.success() {
        return Ok(());
    }
    Err(format!("Browser launcher '{program}' exited with status {:?}. Open {shown} manually.", status.code()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_message_never_holds_what_opens_eva_or_signs_in() {
        assert_eq!(super::plain("http://127.0.0.1:4310/app/#pair=0123"), "http://127.0.0.1:4310/app/");
        assert_eq!(super::plain("http://127.0.0.1:4310/app/#/routines"), "http://127.0.0.1:4310/app/#/routines");
        assert_eq!(super::plain("https://auth.openai.com/oauth/authorize?state=demo"), "https://auth.openai.com/oauth/authorize");
    }
}

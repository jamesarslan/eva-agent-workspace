//! A program of a vendor that is missing: its own command installs it, after one yes.

use super::{one_of, Place};
use eva_plugins::sign_ins::Program;
use eva_tui::{Keys, Paint, Screen};
use std::io::{self, Write};

/// Whether the program is there now. What the person has to know was said.
pub(super) fn there<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, name: &str, program: &Program) -> io::Result<bool> {
    if place.here.find(program.command).is_some() {
        return Ok(true);
    }
    let command = program.install.here();
    let again = place.command("login");
    let missing = if name == program.short() { format!("{name} is not on this computer.") } else { format!("{name} needs {}, and it is not on this computer.", program.name) };
    screen.say(&missing, Paint::warn)?;
    if command.is_empty() {
        screen.say(&format!("Its vendor has an installer for it. Run it, open a new terminal window and type {again} there:"), Paint::dim)?;
        screen.link(program.install.page)?;
        return Ok(false);
    }
    if command.starts_with("npm ") && place.here.find("npm").is_none() {
        screen.say("It comes through npm, a part of Node.js, which is not on this computer. Install Node.js first. How it is installed:", Paint::dim)?;
        screen.link(program.install.page)?;
        return Ok(false);
    }
    let yes = format!("Runs the vendor's own command: {command}");
    match one_of(screen, "Install it now?", &[("Install it", &yes), ("Not now", "Nothing changes")])? {
        Some(0) => {}
        _ => return Ok(false),
    }
    let mut worked = false;
    if !screen.lend(&mut || worked = place.here.install(command))? {
        screen.say(&format!("Run this in a shell, then type {again} again: {command}"), Paint::dim)?;
        return Ok(false);
    }
    if place.here.find(program.command).is_some() {
        return Ok(true);
    }
    screen.say(&match worked {
        // Its folder is only on the search path of terminals that open from now on.
        true => format!("The command ended well, and Eva does not find {} yet. Open a new terminal window and type {again} there. When it is still missing, run this in a shell: {command}", program.command),
        false => format!("It was not installed. What the command printed says why. You can also run it in a shell: {command}"),
    }, Paint::warn)?;
    Ok(false)
}

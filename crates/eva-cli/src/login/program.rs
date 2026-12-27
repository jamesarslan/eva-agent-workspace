//! A plan that is used through the program of its vendor. That program signs in by itself, in this
//! terminal, and keeps the sign-in. Eva asks it only whether somebody is signed in.

use super::{bad, install, one_of, Done, Place};
use crate::chat::commands::eva::wait;
use eva_plugins::sign_ins::{Program, SignIn};
use eva_tui::{Keys, Paint, Screen};
use std::io::{self, Write};

pub(super) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, one: &'static SignIn, program: &'static Program, code: bool) -> io::Result<Done> {
    super::note(screen, one)?;
    let was_there = place.here.find(program.command).is_some();
    if !install::there(screen, place, one.name, program)? {
        return Ok(Done::Stay);
    }
    let ready = if program.status.is_empty() { None } else { wait(screen, &format!("Asking {}…", program.short()), || place.here.signed_in(program))?.flatten() };
    // Nobody knows it, and the person does.
    if program.status.is_empty() && was_there {
        let title = format!("{} is on this computer. Are you signed in there?", one.name);
        match one_of(screen, &title, &[("Use it", "it says so when a sign-in is missing"), ("Sign in", "in the program itself"), ("Sign out", "in every program on this computer")])? {
            Some(0) => return Ok(Done::Through(one)),
            Some(1) => {}
            Some(_) => return out(screen, place, one, program),
            None => return Ok(Done::Back),
        }
    }
    if ready == Some(true) {
        let title = format!("{} is signed in.", one.name);
        match one_of(screen, &title, &[("Use it", ""), ("Sign in with another account", "it takes the place of this one"), ("Sign out", "in every program on this computer")])? {
            Some(0) => return Ok(Done::Through(one)),
            Some(1) => {}
            Some(_) => return out(screen, place, one, program),
            None => return Ok(Done::Back),
        }
    }
    let far = code || place.here.far();
    let inside = program.inside.0;
    screen.say(&if inside.is_empty() {
        format!("{} signs in by itself now. Eva goes on when it is done, and Ctrl+C stops it.", program.short())
    } else {
        format!("{} opens now. Type {inside} in it to sign in, and leave it when you are done. Eva goes on then.", program.short())
    }, Paint::dim)?;
    let args = if far { program.far } else { program.login };
    let mut worked = false;
    if !screen.lend(&mut || worked = place.here.run(program, args))? {
        screen.say(&by_hand(program, args, inside), Paint::dim)?;
        return Ok(Done::Stay);
    }
    let now = wait(screen, &format!("Asking {}…", program.short()), || {
        let known = place.tell_eva(program.engine());
        if program.status.is_empty() { known } else { place.here.signed_in(program) }
    })?.flatten();
    match now {
        Some(true) => {
            screen.say(&format!("{} is signed in.", one.name), Paint::ok)?;
            Ok(Done::Through(one))
        }
        // The program said nothing clear, and its login ended well.
        None if worked || !inside.is_empty() => Ok(Done::Through(one)),
        _ => bad(screen, &format!("Nobody is signed in to {}. What it printed says why. {} begins again.", one.name, place.command(&format!("login {}", one.id)))),
    }
}

/// The same in a shell, for whoever cannot be lent this terminal.
fn by_hand(program: &Program, args: &[&str], inside: &str) -> String {
    let command = [&[program.command], args].concat().join(" ");
    let then = if inside.is_empty() { String::new() } else { format!(", then type {inside} in it") };
    format!("Run this in a shell: {command}{then}")
}

pub(super) fn out<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, one: &SignIn, program: &'static Program) -> io::Result<Done> {
    if place.here.find(program.command).is_none() {
        return bad(screen, &format!("{} is not on this computer, so nobody is signed in here.", program.short()));
    }
    let title = format!("Sign out of {}? {} is signed out too, everywhere on this computer.", one.name, program.short());
    if one_of(screen, &title, &[("Sign out", ""), ("Stay signed in", "")])? != Some(0) {
        return Ok(Done::Back);
    }
    let mut worked = false;
    let inside = program.inside.1;
    if !inside.is_empty() {
        screen.say(&format!("{} opens now. Type {inside} in it, and leave it when you are done. Eva goes on then.", program.short()), Paint::dim)?;
    }
    if !screen.lend(&mut || worked = place.here.run(program, program.logout))? {
        screen.say(&by_hand(program, program.logout, inside), Paint::dim)?;
        return Ok(Done::Stay);
    }
    let known = wait(screen, &format!("Asking {}…", program.short()), || place.tell_eva(program.engine()))?.flatten();
    if program.status.is_empty() && known != Some(false) {
        // Its command ends well, whatever the person did in it.
        return screen.say(&if known == Some(true) { format!("{} still answers with a sign-in.", program.short()) } else { format!("{} is closed. It does not say whether you are signed out.", program.short()) }, Paint::dim).map(|()| Done::Stay);
    }
    if worked || known == Some(false) {
        if let Some(agent) = eva_programs::Agent::parse(one.answers_as()) {
            eva_programs::probe::Cache::forget(&place.data, agent);
        }
        screen.say(&format!("Signed out of {}.", one.name), Paint::dim).map(|()| Done::Stay)
    } else {
        bad(screen, &format!("{} did not sign out. What it printed says why.", program.short()))
    }
}

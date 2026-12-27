//! `eva login` and `eva logout`: the same list and the same sign-ins from a shell.

use super::list::{look, sorted, State};
use super::{out, run, Done, Place};
use crate::chat::{at_terminal, open_terminal};
use crate::front::models;
use crate::{emit_error, eva_data_dir, out_line, print_json, Style};
use eva_plugins::sign_ins::ALL;
use eva_tui::Paint;
use serde_json::json;
use std::io;
use std::process::ExitCode;

#[derive(clap::Args)]
pub(crate) struct LoginArgs {
    /// What to sign in to, for example chatgpt. Without a name you choose from the list.
    ///
    /// Put "code" behind it for a code that you type on another device. Never put a key here: a
    /// shell remembers its commands. Eva asks for a key and hides it.
    #[arg(value_name = "NAME")]
    name: Vec<String>,
    /// Only show what is signed in.
    #[arg(long, conflicts_with = "name")]
    pub(crate) list: bool,
}

#[derive(clap::Args)]
pub(crate) struct LogoutArgs {
    /// What to sign out of, for example chatgpt.
    ///
    /// Without a name you choose from what is signed in here.
    #[arg(value_name = "NAME")]
    name: Vec<String>,
}

fn place() -> Place {
    #[cfg(feature = "full")]
    let place = Place::new(eva_data_dir(), crate::chat::daemon::connect().ok());
    #[cfg(not(feature = "full"))]
    let place = Place::new(eva_data_dir());
    Place { shell: true, ..place }
}

pub(crate) fn login(args: &LoginArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let wanted = args.name.join(" ");
    if args.list || json || (wanted.is_empty() && !at_terminal()) {
        return show(json, style);
    }
    if !at_terminal() {
        return emit_error("A sign-in needs a person at a terminal. eva login --list shows what is signed in.", json, 2);
    }
    let folder = std::env::current_dir().unwrap_or_default();
    let place = Place { answers: models::answers_in(&eva_data_dir(), &folder), ..place() };
    let (raw, mut screen, _) = open_terminal(false)?;
    let mut taken = None;
    let result = match run(&mut screen, &place, &wanted) {
        Ok(Done::Models(find)) => models::choose(&mut screen, &place.data, None, "Which model should answer?", &find).and_then(|chosen| {
            let Some(chosen) = chosen else { return Ok(()) };
            models::keep(&place.data, &folder, &chosen);
            screen.say(&format!("{} answers in this folder now.", chosen.words()), Paint::ok)?;
            taken = Some(());
            Ok(())
        }),
        Ok(Done::Through(one)) => {
            crate::front::programs::refresh_one(&place.data, one.answers_as());
            let find = format!("{}{}", one.answers_as(), models::SHOW);
            models::choose(&mut screen, &place.data, None, "Which model should answer?", &find).and_then(|chosen| {
                let Some(chosen) = chosen else { return Ok(()) };
                models::keep(&place.data, &folder, &chosen);
                screen.say(&format!("{} answers in this folder now.", chosen.words()), Paint::ok)?;
                taken = Some(());
                Ok(())
            })
        }
        other => other.map(drop),
    };
    let closed = screen.close();
    drop(raw);
    result.and(closed)?;
    if taken.is_some() {
        println!("{}", style.dim("Type eva to begin."));
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn logout(args: &LogoutArgs, json: bool) -> io::Result<ExitCode> {
    if json || !at_terminal() {
        return emit_error("Signing out needs a person at a terminal, without --json.", json, 2);
    }
    let place = place();
    let (raw, mut screen, _) = open_terminal(false)?;
    let result = out(&mut screen, &place, &args.name.join(" ")).map(drop);
    let closed = screen.close();
    drop(raw);
    result.and(closed)?;
    Ok(ExitCode::SUCCESS)
}

/// What is there, for a script and for a look.
fn show(json: bool, style: &Style) -> io::Result<ExitCode> {
    let mut states = vec![State::Asking; ALL.len()];
    for (at, state) in look(&place()) {
        states[at] = state;
    }
    let rows = sorted(&states).into_iter().map(|at| (&ALL[at], &states[at]));
    let words = |state: &State| match state {
        State::Ready(words) | State::Found(words) | State::Open(words) => words.clone(),
        State::Asking => "no answer".into(),
    };
    if json {
        let rows: Vec<_> = rows.map(|(one, state)| json!({"id": one.id, "name": one.name, "ready": matches!(state, State::Ready(_)), "state": words(state), "proof": one.proof, "read_on": one.seen})).collect();
        return print_json(&json!({"sign_ins": rows}));
    }
    for (one, state) in rows.filter(|(one, state)| !one.rare || matches!(state, State::Ready(_) | State::Found(_))) {
        out_line(&format!("{:<12} {:<16} {}", one.id, one.name, words(state)))?;
    }
    out_line(&style.dim("Sign in with: eva login NAME"))?;
    Ok(ExitCode::SUCCESS)
}

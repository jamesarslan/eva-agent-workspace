//! `eva chatgpt`: Eva's own sign-in to a ChatGPT plan, as OpenAI offers it to open-source apps.
//!
//! It needs neither Codex nor a running Eva. The running one uses the same private files, so what
//! happens here counts there at once. `/login` can call the same functions.

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use clap::Subcommand;
use eva_turns::plan::{self, sign_in::{Account, Signed, Trouble, Waiting, MANAGE_USAGE, USING_PLAN, WELCOME}};
use serde_json::json;

use crate::{emit_error, eva_data_dir};

/// How long Eva waits for the person in the browser.
const LONGEST: Duration = Duration::from_secs(600);

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Show the ChatGPT accounts that Eva is signed in to herself.
    List,
    /// Sign in to ChatGPT in your browser, so that Eva Native can use the models of your plan.
    SignIn {
        /// Sign in again to this account, by its name or ID. Without it you add an account.
        #[arg(long, value_name = "NAME")]
        account: Option<String>,
        /// Ask again for the use of the plan, when you said no before.
        #[arg(long, requires = "account")]
        turn_on: bool,
        /// Only show the address, for example over SSH.
        #[arg(long)]
        no_browser: bool,
    },
    /// Sign out of an account here and at OpenAI.
    SignOut {
        /// The account, by its name or ID.
        account: String,
        /// Forget the account too, and not only its sign-in.
        #[arg(long)]
        remove: bool,
    },
    /// Show the models that an account can use now.
    Models {
        /// The account, by its name or ID. Without it the first one that is ready.
        account: Option<String>,
    },
}

pub(crate) fn run(action: Option<Action>, json: bool) -> io::Result<ExitCode> {
    let action = action.unwrap_or(Action::List);
    if json && matches!(action, Action::SignIn { .. }) {
        return emit_error("Signing in needs a person at a terminal. Run it without --json.", json, 1);
    }
    let dir = eva_data_dir();
    eva_turns::keep_facts_in(&dir);
    let mut out = io::stdout().lock();
    let done = match action {
        Action::List => list(&dir, json, &mut out),
        Action::SignIn { account, turn_on, no_browser } => {
            sign_in(&dir, account.as_deref(), turn_on, &|address| !no_browser && open(address), &mut out)
        }
        Action::SignOut { account, remove } => sign_out(&dir, &account, remove, json, &mut out),
        Action::Models { account } => models(&dir, account.as_deref(), json, &mut out),
    };
    drop(out);
    match done {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(Failed::Said(why)) => emit_error(&why, json, 1),
        Err(Failed::Out(error)) => Err(error),
    }
}

/// What ends a command early: a sentence for the person, or a terminal that is gone.
pub(crate) enum Failed {
    Said(String),
    Out(io::Error),
}

impl From<io::Error> for Failed {
    fn from(error: io::Error) -> Self {
        Self::Out(error)
    }
}

impl From<Trouble> for Failed {
    fn from(trouble: Trouble) -> Self {
        Self::Said(trouble.to_string())
    }
}

/// The account that a person named, by its e-mail address or by its name in Eva.
pub(crate) fn find(dir: &Path, name: &str) -> Result<Account, Failed> {
    let name = name.trim();
    let accounts = plan::accounts(dir).list()?;
    accounts.into_iter().find(|one| plan::name(&one.id) == name || one.label.eq_ignore_ascii_case(name))
        .ok_or_else(|| Failed::Said(format!("There is no ChatGPT account called \"{name}\". See them with: eva chatgpt")))
}

fn state(account: &Account) -> &'static str {
    match (account.signed_in, account.uses_plan) {
        (false, _) => "signed out",
        (true, false) => "signed in, but may not use the plan",
        (true, true) => "ready",
    }
}

fn list(dir: &Path, json: bool, out: &mut dyn Write) -> Result<(), Failed> {
    let accounts = plan::accounts(dir).list()?;
    if json {
        let rows = accounts.iter().map(|one| json!({"id": plan::name(&one.id), "label": one.label, "signed_in": one.signed_in, "uses_plan": one.uses_plan}));
        print(out, &json!({"accounts": rows.collect::<Vec<_>>(), "manage": MANAGE_USAGE}))?;
        return Ok(());
    }
    if accounts.is_empty() {
        writeln!(out, "Eva is not signed in to ChatGPT herself. Sign in with: eva chatgpt sign-in")?;
        writeln!(out, "A sign-in of Codex is another way, and it stays as it is.")?;
        return Ok(());
    }
    for one in &accounts {
        writeln!(out, "{}  {}  {}", plan::name(&one.id), eva_tui::clean(&one.label), state(one))?;
    }
    writeln!(out, "Use one with: eva run --account <name> \"…\"")?;
    writeln!(out, "See and limit what Eva uses of your plan: {MANAGE_USAGE}")?;
    Ok(())
}

/// Begins a sign-in. `account` is a saved one that signs in again.
pub(crate) fn begin(dir: &Path, account: Option<&str>, turn_on: bool) -> Result<Waiting, Failed> {
    let known = account.map(|name| find(dir, name)).transpose()?;
    Ok(plan::accounts(dir).begin(known.as_ref().map(|one| one.id.as_str()), turn_on)?)
}

/// Waits for the person, and learns the models of the plan.
pub(crate) fn finish(dir: &Path, waiting: Waiting, longest: Duration, stop: &AtomicBool) -> Result<Signed, Failed> {
    let signed = waiting.finish(longest, stop)?;
    plan::forget(dir, &signed.account.id);
    if signed.account.uses_plan {
        // Without the list the first turn asks for it.
        let _ = plan::models(dir, &signed.account.id, true);
    }
    Ok(signed)
}

fn sign_in(dir: &Path, account: Option<&str>, turn_on: bool, open: &dyn Fn(&str) -> bool, out: &mut dyn Write) -> Result<(), Failed> {
    let waiting = begin(dir, account, turn_on)?;
    if open(waiting.address()) {
        writeln!(out, "Your browser shows the sign-in page of OpenAI. Eva goes on here when you are done there.")?;
        writeln!(out, "Nothing opened? Open this address in a browser on this computer:")?;
    } else {
        let port = waiting.port();
        writeln!(out, "Open this address in a browser on this computer.")?;
        writeln!(out, "Your browser is on another computer? First run there, and leave it open: ssh -L {port}:127.0.0.1:{port} <this computer>")?;
    }
    writeln!(out, "\n{}\n", waiting.address())?;
    out.flush()?;
    let signed = finish(dir, waiting, LONGEST, &AtomicBool::new(false))?;
    let label = eva_tui::clean(&signed.account.label);
    if !signed.account.uses_plan {
        writeln!(out, "Signed in to ChatGPT as {label}, but Eva may not use the plan.")?;
        writeln!(out, "To allow it: eva chatgpt sign-in --turn-on --account {}", plan::name(&signed.account.id))?;
        return Ok(());
    }
    writeln!(out, "Signed in to ChatGPT as {label}. {USING_PLAN}.")?;
    if signed.first {
        writeln!(out, "{WELCOME} {MANAGE_USAGE}")?;
    }
    writeln!(out, "Try it: eva run --account {} \"What is in this folder?\"", plan::name(&signed.account.id))?;
    Ok(())
}

fn sign_out(dir: &Path, name: &str, remove: bool, json: bool, out: &mut dyn Write) -> Result<(), Failed> {
    let account = find(dir, name)?;
    let accounts = plan::accounts(dir);
    let done = if remove { accounts.remove(&account.id) } else { accounts.sign_out(&account.id) }?;
    plan::forget(dir, &account.id);
    if json {
        print(out, &json!({"account": plan::name(&account.id), "says": done.sentence()}))?;
    } else {
        writeln!(out, "{}", done.sentence())?;
    }
    Ok(())
}

fn models(dir: &Path, name: Option<&str>, json: bool, out: &mut dyn Write) -> Result<(), Failed> {
    let account = match name {
        Some(name) => find(dir, name)?,
        None => plan::ready(dir).into_iter().next().ok_or_else(|| Failed::Said("Eva is not signed in to ChatGPT herself. Sign in with: eva chatgpt sign-in".into()))?,
    };
    let models = plan::models(dir, &account.id, true)?;
    if json {
        print(out, &json!({"account": plan::name(&account.id), "models": models}))?;
        return Ok(());
    }
    writeln!(out, "{USING_PLAN}: {}", eva_tui::clean(&account.label))?;
    for model in &models {
        writeln!(out, "{}  {}", eva_tui::clean(&model.id), eva_tui::clean(&model.label))?;
    }
    if models.is_empty() {
        writeln!(out, "OpenAI lists no model for this ChatGPT plan now.")?;
    }
    Ok(())
}

fn print(out: &mut dyn Write, value: &serde_json::Value) -> io::Result<()> {
    writeln!(out, "{value:#}")
}

/// Before the data folder goes: OpenAI hears that the sign-ins end. Without a network they end there
/// by themselves after a while.
pub(crate) fn sign_out_of_all(dir: &Path) {
    let accounts = plan::accounts(dir);
    for account in accounts.list().unwrap_or_default().iter().filter(|account| account.signed_in) {
        let _ = accounts.sign_out(&account.id);
    }
}

/// Shows the page in the browser of this computer. False where there is none, as over SSH.
fn open(address: &str) -> bool {
    let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("SSH_CONNECTION") || set("SSH_TTY") || cfg!(target_os = "linux") && !set("DISPLAY") && !set("WAYLAND_DISPLAY") {
        return false;
    }
    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        // Not through `cmd`, which would read the rest of an address after `&` as a command.
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let Some(program) = crate::program_lookup::find_program(program) else { return false };
    let started = Command::new(program).args(args).arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    started.is_ok_and(|end| end.success())
}

#[cfg(test)]
mod tests;

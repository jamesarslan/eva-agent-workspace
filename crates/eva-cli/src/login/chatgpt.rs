//! ChatGPT, in two ways. Eva signs in herself, as OpenAI offers it to open-source apps, or Codex
//! does with its own login: then Codex keeps the sign-in, and Eva shows the page for it.

use super::{bad, install, one_of, Done, Place};
use crate::chatgpt_cmd::{self, Failed};
use crate::chat::commands::eva::{wait, wait_and_stop, wait_and_stop_with_key};
use eva_harness::HarnessError;
use eva_plugins::sign_ins::CODEX;
use eva_tui::{Keys, Paint, Screen};
use eva_turns::codex::{How, SignIn};
use eva_turns::plan;
use eva_turns::plan::sign_in::{Account, MANAGE_USAGE, USING_PLAN, WELCOME};
use serde_json::Value;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const BEGINS: &str = "Codex could not begin the sign-in. Try it again.";
const BAD_LINK: &str = "The sign-in address is not a valid web link. Try signing in again.";
const FINISH_WITH_LINK: &str = "Finish sign-in in your browser · U show full link · Esc cancel";
const FINISH_WITHOUT_KEY: &str = "Finish sign-in in your browser · Esc cancel";
const SIGN_IN_LABEL: &str = "OpenAI sign-in page";

/// Whether this local browser sign-in should use the compact clickable view instead of flooding
/// the transcript with the full authorization URL.
fn compact_browser<K: Keys, W: Write>(screen: &Screen<K, W>, place: &Place, opened: bool) -> bool {
    opened && !place.here.far() && screen.can_link()
}

/// Whether `url` is a plain HTTP(S) address safe to embed inside an OSC 8 clickable label.
pub(super) fn safe_sign_in_url(url: &str) -> bool {
    (url.starts_with("https://") || url.starts_with("http://")) && eva_tui::is_clickable_url(url)
}

/// Show a short clickable label when the local browser actually opened on a link-capable terminal,
/// with `U` to print the full address on demand. Falls back to printing the full address up front
/// for SSH, words/screen reader, `NO_COLOR`, unsupported terminals, or a failed open.
pub(super) fn wait_for_browser<K: Keys, W: Write, T: Send>(
    screen: &mut Screen<K, W>,
    place: &Place,
    opened: bool,
    address: &str,
    extra: Option<&str>,
    work: impl FnOnce(&AtomicBool) -> T + Send,
) -> io::Result<Option<T>> {
    if compact_browser(screen, place, opened) {
        screen.say("Your browser shows the sign-in page of OpenAI. Eva goes on here when you are done there.", Paint::dim)?;
        if safe_sign_in_url(address) {
            screen.link_label(SIGN_IN_LABEL, address)?;
        }
        if let Some(note) = extra {
            screen.say(note, Paint::dim)?;
        }
        let full = address.to_string();
        return wait_and_stop_with_key(
            screen,
            FINISH_WITH_LINK,
            'u',
            move |screen| {
                if safe_sign_in_url(&full) {
                    screen.link(&full)?;
                } else {
                    screen.say(BAD_LINK, Paint::warn)?;
                }
                Ok(Some(FINISH_WITHOUT_KEY))
            },
            work,
        );
    }
    if opened && safe_sign_in_url(address) {
        screen.say("Your browser shows the sign-in page of OpenAI. Eva goes on here when you are done there. Nothing opened? Open it yourself:", Paint::dim)?;
        screen.link(address)?;
        if let Some(note) = extra {
            screen.say(note, Paint::dim)?;
        }
    }
    wait_and_stop(screen, "Waiting for your browser", work)
}

/// The sign-in that Codex itself uses, the same that `--account chatgpt` means.
fn usual() -> SignIn {
    SignIn { program: CODEX.command.into(), home: None }
}

/// The plan of an account, in words.
pub(super) fn plan(account: &Value) -> String {
    match account["account"]["planType"].as_str().unwrap_or_default() {
        "" | "unknown" => "signed in".into(),
        plan => {
            let word = plan.split(['_', ' ']).next().unwrap_or(plan);
            let mut letters = word.chars();
            let first = letters.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
            format!("signed in · {first}{}", letters.as_str())
        }
    }
}

fn who(account: &Value) -> &str {
    account["account"]["email"].as_str().unwrap_or_default()
}

fn words(error: &HarnessError) -> String {
    match error {
        HarnessError::ModelAccount(why) | HarnessError::Model(why) => why.clone(),
        other => other.to_string(),
    }
}

/// What a row of the menu does.
#[derive(Clone)]
enum Row {
    Models(String),
    Another,
    Instead,
    Out,
}

/// Which of the two ways the person asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum By {
    /// None yet, so Eva asks.
    Ask,
    Codex,
    /// Codex, with a code for another device. Eva's own way has none.
    Code,
}

/// The accounts that Eva is signed in to herself, also those that signed out by now.
fn own_accounts(place: &Place) -> Vec<Account> {
    plan::accounts(&place.data).list().unwrap_or_default()
}

pub(super) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, by: By) -> io::Result<Done> {
    if by != By::Ask {
        return through_codex(screen, place, by == By::Code);
    }
    /// What a row does.
    enum Take {
        Models(String),
        Own(Option<String>, bool),
        Codex,
        Out,
    }
    let has_codex = place.here.find(CODEX.command).is_some();
    let codex = place.here.codex();
    let there = if has_codex { wait(screen, "Asking Codex…", || codex.account(&usual()))?.and_then(Result::ok) } else { None };
    let mine = own_accounts(place);
    let mut rows: Vec<(String, String, Take)> = Vec::new();
    for one in &mine {
        let account = Some(plan::name(&one.id));
        rows.push(match (one.signed_in, one.uses_plan) {
            (true, true) => (format!("Choose a model of {}", one.label), "Eva's own sign-in".into(), Take::Models(format!("{}{}", one.label, crate::front::models::SHOW))),
            (true, false) => (format!("Let Eva use the plan of {}", one.label), "OpenAI asks you once more".into(), Take::Own(account, true)),
            (false, _) => (format!("Sign in again as {}", one.label), "with your browser".into(), Take::Own(account, false)),
        });
    }
    if there.is_some() {
        rows.push(("Choose a model through Codex".into(), "Codex is signed in".into(), Take::Models("chatgpt".into())));
    }
    let any = !rows.is_empty();
    let another = mine.iter().any(|one| one.signed_in);
    let browser = (if another { "Add another account" } else { "Sign in with your browser" }.to_string(), if place.here.far() { "needs a connection with ssh -L" } else { "Eva's own sign-in at OpenAI" }.to_string(), Take::Own(None, false));
    let through = ("Through Codex".to_string(), match (has_codex, there.is_some(), place.here.far()) {
        (false, ..) => "OpenAI's program, not installed yet",
        (true, true, _) => "another account, or sign out",
        (true, false, true) => "a code for any device",
        (true, false, false) => "OpenAI's program keeps the sign-in",
    }.to_string(), Take::Codex);
    // OpenAI gives Eva no code for another device. Codex has one, so over SSH it is the easy way.
    if place.here.far() { rows.extend([through, browser]) } else { rows.extend([browser, through]) }
    if mine.iter().any(|one| one.signed_in) {
        rows.push(("Sign out".into(), "of an account of Eva's own sign-in".into(), Take::Out));
    }
    let title = if any { "ChatGPT" } else { "How do you want to sign in to ChatGPT?" };
    let shown: Vec<(&str, &str)> = rows.iter().map(|(name, about, _)| (name.as_str(), about.as_str())).collect();
    match one_of(screen, title, &shown)?.map(|at| rows.swap_remove(at).2) {
        Some(Take::Models(find)) => Ok(Done::Models(find)),
        Some(Take::Own(account, turn_on)) => own(screen, place, account.as_deref(), turn_on),
        Some(Take::Codex) => through_codex(screen, place, false),
        Some(Take::Out) => match which(screen, "Sign out of which account?", mine.into_iter().filter(|one| one.signed_in).collect())? {
            Some(account) => own_out(screen, place, &account),
            None => Ok(Done::Back),
        },
        None => Ok(Done::Back),
    }
}

/// The only account, or the one that the person takes.
fn which<K: Keys, W: Write>(screen: &mut Screen<K, W>, title: &str, mut of: Vec<Account>) -> io::Result<Option<Account>> {
    if of.len() < 2 {
        return Ok(of.pop());
    }
    let rows: Vec<(&str, &str)> = of.iter().map(|one| (one.label.as_str(), "")).collect();
    Ok(one_of(screen, title, &rows)?.map(|at| of.swap_remove(at)))
}

fn said(why: Failed) -> String {
    match why {
        Failed::Said(why) => why,
        Failed::Out(why) => why.to_string(),
    }
}

/// Eva's own sign-in. `account` is a saved one that signs in again, `turn_on` asks once more for
/// the use of its plan.
fn own<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, account: Option<&str>, turn_on: bool) -> io::Result<Done> {
    let waiting = match chatgpt_cmd::begin(&place.data, account, turn_on) {
        Ok(waiting) => waiting,
        Err(why) => return bad(screen, &said(why)),
    };
    let address = waiting.address().to_string();
    if !safe_sign_in_url(&address) {
        return bad(screen, BAD_LINK);
    }
    let opened = !place.here.far() && place.here.open(&address).is_ok();
    if !opened {
        let port = waiting.port();
        screen.say("Open this page in a browser on this computer:", Paint::dim)?;
        screen.link(&address)?;
        screen.say(&format!("Your browser is on another computer? Run this there first and leave it open: ssh -L {port}:127.0.0.1:{port} and the name of this computer. Or press Esc and take the way through Codex: {}", place.command("login chatgpt code")), Paint::dim)?;
    }
    let (data, long) = (place.data.clone(), place.here.patience());
    let end = wait_for_browser(screen, place, opened, &address, None, move |stop| {
        chatgpt_cmd::finish(&data, waiting, long, stop)
    })?;
    let signed = match end {
        Some(Ok(signed)) => signed,
        Some(Err(why)) => return bad(screen, &said(why)),
        None => return bad(screen, "The sign-in broke off. Try it again."),
    };
    let label = eva_tui::clean(&signed.account.label);
    if !signed.account.uses_plan {
        screen.say(&format!("You are signed in as {label}, and Eva may not use the plan. {} asks again when you want it.", place.command("login chatgpt")), Paint::warn)?;
        return Ok(Done::Stay);
    }
    screen.say(&format!("You are signed in as {label}. {USING_PLAN}."), Paint::ok)?;
    if signed.first {
        screen.say(WELCOME, Paint::dim)?;
        screen.link(MANAGE_USAGE)?;
    }
    Ok(Done::Models(format!("{label}{}", crate::front::models::SHOW)))
}

fn own_out<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, account: &Account) -> io::Result<Done> {
    let label = eva_tui::clean(&account.label);
    if one_of(screen, &format!("Sign out of {label}? Only Eva is signed out, here and at OpenAI."), &[("Sign out", ""), ("Stay signed in", "")])? != Some(0) {
        return Ok(Done::Back);
    }
    let done = wait(screen, "OpenAI ends the sign-in…", || {
        let done = plan::accounts(&place.data).sign_out(&account.id);
        plan::forget(&place.data, &account.id);
        done
    })?;
    match done {
        Some(Ok(done)) => screen.say(done.sentence(), Paint::dim).map(|()| Done::Stay),
        Some(Err(why)) => bad(screen, &why.to_string()),
        None => bad(screen, "The sign-out broke off. Try it again."),
    }
}

/// The state for the list, without asking anybody but Codex.
pub(super) fn state(place: &Place) -> super::list::State {
    use super::list::State;
    let mine = plan::ready(&place.data).len();
    let codex = place.here.find(CODEX.command).and_then(|_| place.here.codex().account(&usual()).ok());
    match (mine, codex) {
        (0, Some(account)) => State::Ready(plan(&account)),
        (0, None) => State::Open("sign in".into()),
        (1, None) => State::Ready("signed in".into()),
        (mine, codex) => State::Ready(format!("signed in · {} accounts", mine + usize::from(codex.is_some()))),
    }
}

fn through_codex<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, code: bool) -> io::Result<Done> {
    if !install::there(screen, place, "This way", &CODEX)? {
        return Ok(Done::Stay);
    }
    let codex = place.here.codex();
    let before = wait(screen, "Asking Codex…", || codex.account(&usual()))?.and_then(Result::ok);
    let saved = crate::front::accounts::plans(&place.data);
    if before.is_some() || !saved.is_empty() {
        let mut title = "ChatGPT".to_string();
        let mut rows: Vec<(String, &str, Row)> = Vec::new();
        if let Some(account) = &before {
            title = format!("ChatGPT is {}.", plan(account));
            let name = if saved.is_empty() || who(account).is_empty() { String::new() } else { format!(" of {}", who(account)) };
            rows.push((format!("Choose a model{name}"), "with the plan that is signed in", Row::Models("chatgpt".into())));
        }
        for (_, label) in &saved {
            rows.push((format!("Choose a model of {label}"), "another plan of yours", Row::Models(format!("{label}{}", crate::front::models::SHOW))));
        }
        match &before {
            Some(_) => {
                if apart(place) {
                    rows.push(("Add another account".into(), "this one stays signed in", Row::Another));
                }
                rows.push(("Sign in with another account".into(), "it takes the place of this one", Row::Instead));
                rows.push(("Sign out".into(), "of Codex on this computer", Row::Out));
            }
            None => rows.push(("Sign in".into(), "with the account that Codex itself uses", Row::Instead)),
        }
        let shown: Vec<(&str, &str)> = rows.iter().map(|(name, about, _)| (name.as_str(), *about)).collect();
        match one_of(screen, &title, &shown)?.map(|at| rows[at].2.clone()) {
            Some(Row::Models(find)) => return Ok(Done::Models(find)),
            Some(Row::Another) => return another(screen, place, code),
            Some(Row::Instead) => {}
            Some(Row::Out) => return sign_out(screen, place),
            None => return Ok(Done::Back),
        }
    }
    let Some(account) = sign_in(screen, place, &usual(), code)? else { return Ok(Done::Stay) };
    screen.say(&format!("ChatGPT is {}.", plan(&account)), Paint::ok)?;
    if before.as_ref().is_some_and(|before| who(before) != who(&account)) {
        screen.say(&format!("It is another account than before: {}", who(&account)), Paint::dim)?;
    }
    Ok(Done::Models("chatgpt".into()))
}

/// Whether an account can stand beside the usual one here. The running Eva keeps the list of them.
fn apart(place: &Place) -> bool {
    #[cfg(feature = "full")]
    return super::key::on_this_computer_eva(place).is_some();
    #[cfg(not(feature = "full"))]
    {
        let _ = place;
        false
    }
}

#[cfg(not(feature = "full"))]
fn another<K: Keys, W: Write>(_: &mut Screen<K, W>, _: &Place, _: bool) -> io::Result<Done> {
    Ok(Done::Back)
}

/// A second account with a folder of its own, so that the first one stays.
#[cfg(feature = "full")]
fn another<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, code: bool) -> io::Result<Done> {
    use serde_json::json;
    let Some(eva) = super::key::on_this_computer_eva(place) else { return Ok(Done::Back) };
    let post = |body: Value| crate::chat::commands::eva::call(eva, "POST", "/api/local/agent-profiles", Some(&body));
    let eva_tui::Choice::Made(label) = screen.ask_line("What do you call the other account? For example Personal.", false)? else { return Ok(Done::Back) };
    let label = label.trim();
    if label.is_empty() {
        return Ok(Done::Back);
    }
    let added = match post(json!({"action": "add", "agent": "codex", "label": label})) {
        Ok(added) => added["profile"]["id"].as_str().unwrap_or_default().to_string(),
        Err(why) => return bad(screen, &why),
    };
    let forget = || {
        let _ = post(json!({"action": "remove", "id": added}));
    };
    let Some(home) = crate::front::accounts::home_of(&place.data, &added) else {
        forget();
        return bad(screen, "The running Eva keeps her data in another folder. Add the account on her page, under Models.");
    };
    if sign_in(screen, place, &SignIn { home: Some(home), ..usual() }, code)?.is_none() {
        forget();
        return Ok(Done::Stay);
    }
    match post(json!({"action": "check", "id": added})) {
        Ok(checked) if checked["profile"]["ready"] == true => {
            screen.say(&format!("{label} is signed in, and the account from before is too."), Paint::ok)?;
            Ok(Done::Models(format!("{label}{}", crate::front::models::SHOW)))
        }
        Ok(_) => bad(screen, &format!("{label} is saved, and Codex does not confirm its sign-in yet. Look at it under Models on Eva's page.")),
        Err(why) => bad(screen, &why),
    }
}

/// Let Codex sign in, and wait for the person. The account, or nothing when it did not work and
/// the person knows why.
fn sign_in<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, whose: &SignIn, code: bool) -> io::Result<Option<Value>> {
    fn no<K: Keys, W: Write>(screen: &mut Screen<K, W>, why: &str) -> io::Result<Option<Value>> {
        bad(screen, why).map(|_| None)
    }
    let codex = place.here.codex();
    let mut how = if code || place.here.far() { How::Code } else { How::Browser };
    let login = loop {
        let begun = wait(screen, "Codex begins the sign-in…", || codex.sign_in(whose, how))?;
        let login = match begun {
            Some(Ok(login)) => login,
            Some(Err(why)) => return no(screen, &words(&why)),
            None => return no(screen, BEGINS),
        };
        if !safe_sign_in_url(&login.page().url) {
            return no(screen, BAD_LINK);
        }
        if how == How::Code || place.here.open(&login.page().url).is_ok() {
            break login;
        }
        screen.say("No browser opens on this computer, so you get a code instead.", Paint::dim)?;
        how = How::Code;
    };
    let page_code = login.page().code.clone();
    let address = login.page().url.clone();
    let opened = how == How::Browser;
    let long = place.here.patience();
    let late = format!("Nobody confirmed the sign-in in time. Nothing was changed. {} begins again.", place.command("login chatgpt"));
    let finish = move |stop: &AtomicBool| {
        let since = Instant::now();
        loop {
            // Leaving this drops the sign-in, and Codex forgets it.
            if stop.load(Ordering::SeqCst) {
                return Err("The sign-in was stopped. Nothing was changed.".to_string());
            }
            if since.elapsed() > long {
                return Err(late);
            }
            if let Some(end) = login.wait(Duration::from_millis(50)) {
                return end.map_err(|why| words(&why));
            }
        }
    };
    let end = match page_code {
        Some(code) => {
            screen.say("Open this page on any device, sign in to ChatGPT there and type the code:", Paint::dim)?;
            screen.link(&address)?;
            screen.say(&code, Paint::bold)?;
            screen.say("Only type it if you asked for it here. When ChatGPT refuses codes, switch them on in its security settings.", Paint::dim)?;
            wait_and_stop(screen, "Waiting for the code", finish)?
        }
        None => {
            let other = format!("For a browser on another device: Esc, then {}", place.command("login chatgpt code"));
            if !opened {
                screen.say("Open this page in a browser and sign in to ChatGPT there:", Paint::dim)?;
                screen.link(&address)?;
                screen.say(&other, Paint::dim)?;
            }
            wait_for_browser(screen, place, opened, &address, Some(&other), finish)?
        }
    };
    match end {
        Some(Ok(())) => {}
        Some(Err(why)) => return no(screen, &why),
        None => return no(screen, BEGINS),
    }
    // The program that ran until now knows only the account from before.
    codex.end(whose);
    let after = wait(screen, "Codex signs in…", || {
        let account = codex.account(whose);
        place.tell_eva(CODEX.command);
        account
    })?;
    match after {
        Some(Ok(account)) => Ok(Some(account)),
        Some(Err(why)) => no(screen, &words(&why)),
        None => no(screen, BEGINS),
    }
}

pub(super) fn sign_out<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place) -> io::Result<Done> {
    let mine: Vec<Account> = own_accounts(place).into_iter().filter(|one| one.signed_in).collect();
    if !mine.is_empty() {
        let has_codex = place.here.find(CODEX.command).is_some();
        let codex = place.here.codex();
        let there = has_codex && wait(screen, "Asking Codex…", || codex.account(&usual()).is_ok())? == Some(true);
        let mut rows: Vec<(&str, &str)> = mine.iter().map(|one| (one.label.as_str(), "Eva's own sign-in")).collect();
        if there || !crate::front::accounts::plans(&place.data).is_empty() {
            rows.push(("Through Codex", "OpenAI's program"));
        }
        match if rows.len() > 1 { one_of(screen, "Sign out of which one?", &rows)? } else { Some(0) } {
            Some(at) if at < mine.len() => return own_out(screen, place, &mine[at]),
            Some(_) => {}
            None => return Ok(Done::Back),
        }
    }
    if place.here.find(CODEX.command).is_none() {
        return bad(screen, "Nobody is signed in to ChatGPT here.");
    }
    #[cfg(feature = "full")]
    if let Some(eva) = super::key::on_this_computer_eva(place) {
        let saved = crate::front::accounts::plans(&place.data);
        if !saved.is_empty() {
            let mut rows = vec![("The account of Codex", "in every program on this computer")];
            rows.extend(saved.iter().map(|(_, label)| (label.as_str(), "only here in Eva")));
            match one_of(screen, "Sign out of which account?", &rows)? {
                Some(0) => {}
                Some(at) => return leave(screen, eva, &saved[at - 1]),
                None => return Ok(Done::Back),
            }
        }
    }
    let title = "Sign out of ChatGPT? Codex is signed out too, in every program on this computer.";
    if one_of(screen, title, &[("Sign out", ""), ("Stay signed in", "")])? != Some(0) {
        return Ok(Done::Back);
    }
    let codex = place.here.codex();
    let done = wait(screen, "Codex signs out…", || {
        let done = codex.sign_out(&usual());
        place.tell_eva(CODEX.command);
        done
    })?;
    match done {
        Some(Ok(())) => screen.say("Signed out of ChatGPT.", Paint::dim).map(|()| Done::Stay),
        Some(Err(why)) => bad(screen, &words(&why)),
        None => bad(screen, "Codex did not answer. Try it again."),
    }
}

/// Sign out of an account that Eva keeps apart. It leaves the list, so that its name is free again.
#[cfg(feature = "full")]
fn leave<K: Keys, W: Write>(screen: &mut Screen<K, W>, eva: &dyn crate::chat::api::ChatApi, (id, label): &(String, String)) -> io::Result<Done> {
    if one_of(screen, &format!("Sign out of {label}? Your other accounts stay."), &[("Sign out", ""), ("Stay signed in", "")])? != Some(0) {
        return Ok(Done::Back);
    }
    for action in ["sign_out", "remove"] {
        let body = serde_json::json!({"action": action, "id": id});
        if let Err(why) = crate::chat::commands::eva::call(eva, "POST", "/api/local/agent-profiles", Some(&body)) {
            return bad(screen, &why);
        }
    }
    screen.say(&format!("Signed out of {label}."), Paint::dim)?;
    // The chat may have used this account, so the person takes what answers next.
    Ok(Done::Models(String::new()))
}

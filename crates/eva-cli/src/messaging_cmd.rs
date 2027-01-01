//! Owner-only setup for private text channels. Reuse the running receiver.
//! Secrets are entered with terminal echo off and never accepted as arguments.
use crate::daemon_client::DaemonClient;
use crate::project_cmd::{socket_of, socket_request_within};
use eva_setup::{RealHost, SetupHost};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(clap::Subcommand)]
enum Action {
    /// List connections without account numbers, credentials or one-time links.
    Status,
    /// Add a Telegram bot, or link the bot already configured on this computer.
    Telegram,
    /// Add a WhatsApp Business phone number using the Cloud API.
    Whatsapp,
    /// Manage who can chat and receive PDFs on a linked WhatsApp phone.
    Senders,
    /// Show pairing instructions or confirm your Telegram user ID.
    Pair { id: String },
    /// Choose the projects this connection can see and whether to share progress counts.
    Projects { id: String },
    /// Stop a connection and remove its saved access from Eva.
    Disconnect { id: String },
}

const API: &str = "/api/local/channels";
const OFFLINE: &str = "Open Eva on this computer and run eva messaging again.";
const CHECK: &str =
    "Eva couldn’t confirm the result. Check eva messaging status before trying again.";
const OLD: &str = "This copy of Eva doesn’t support messaging. Update the app and reopen it.";
const OWNER: &str = "Sign in as the owner on the computer running Eva.";
const NO_TERMINAL: &str = "Open an interactive terminal on this computer to set up messaging. For a summary use eva messaging status --json.";
type Result<T> = std::result::Result<T, &'static str>;

// Decode only the expected fields. Do not print provider or daemon errors verbatim.
#[derive(Deserialize)]
struct Report {
    can_connect: bool,
    #[serde(default)]
    device: Value,
    #[serde(default)]
    legacy_telegram: bool,
    existing_telegram: Option<Existing>,
    accounts: Vec<Account>,
    #[serde(default)]
    projects: Vec<Project>,
}

#[derive(Deserialize)]
struct Existing {
    bot_id: String,
    peer_hint: String,
}

#[derive(Deserialize)]
struct Project {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Account {
    id: String,
    kind: String,
    label: String,
    state: String,
    #[serde(default)]
    existing: bool,
    #[serde(default)]
    project_ids: Vec<String>,
    #[serde(default)]
    show_progress: bool,
    #[serde(default)]
    peer_hint: String,
    #[serde(default)]
    bot_name: String,
    pair_url: Option<String>,
    webhook_url: Option<String>,
}

trait Receiver {
    fn request(&self, body: Option<&Value>) -> Result<Report>;
}

struct Local(std::path::PathBuf);

impl Receiver for Local {
    fn request(&self, body: Option<&Value>) -> Result<Report> {
        let method = if body.is_some() { "POST" } else { "GET" };
        let unavailable = if body.is_some() { CHECK } else { OFFLINE };
        let (status, reply) = if let Some(socket) = socket_of(&self.0) {
            // Never replay a possibly delivered POST over a second transport.
            let (status, raw) =
                socket_request_within(&socket, method, API, body, Duration::from_secs(30))
                    .map_err(|e| if e.sent { unavailable } else { OFFLINE })?;
            (status, serde_json::from_str(&raw).unwrap_or(Value::Null))
        } else {
            DaemonClient::for_messaging(&self.0)
                .map_err(|_| OFFLINE)?
                .request_here(method, API, &[], body)
                .map_err(|_| unavailable)?
        };
        match status {
            200 => serde_json::from_value(reply).map_err(|_| unavailable),
            401 | 403 => Err(OWNER),
            404 => Err(OLD),
            400 | 409 => Err("Eva declined this change. Check the connection name, credentials and current pairing in Settings → Messaging."),
            _ => Err(unavailable),
        }
    }
}

trait Dialog {
    fn ask(&mut self, prompt: &str, secret: bool) -> Result<String>;
    fn note(&mut self, line: &str) -> Result<()>;
}

struct Terminal;

impl Dialog for Terminal {
    fn ask(&mut self, prompt: &str, secret: bool) -> Result<String> {
        let mut answer = String::new();
        if secret {
            answer = crate::lanes_cmd::read_secret_tty(prompt)
                .map_err(|_| "Cancelled. No credentials sent.")?;
        } else {
            let mut err = io::stderr();
            write!(err, "{prompt}")
                .and_then(|_| err.flush())
                .map_err(|_| NO_TERMINAL)?;
            if io::stdin()
                .read_line(&mut answer)
                .map_err(|_| NO_TERMINAL)?
                == 0
            {
                return Err("Cancelled. Nothing was changed.");
            }
        }
        Ok(answer.trim().to_owned())
    }
    fn note(&mut self, line: &str) -> Result<()> {
        writeln!(io::stderr(), "{line}").map_err(|_| NO_TERMINAL)
    }
}

fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(80)
        .collect()
}

fn tag(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn digits(s: &str) -> bool {
    (1..=24).contains(&s.len()) && !s.starts_with('0') && s.bytes().all(|c| c.is_ascii_digit())
}

impl Account {
    fn valid(&self) -> bool {
        self.id.len() == 32
            && self.id.bytes().all(|b| b.is_ascii_hexdigit())
            && matches!(self.kind.as_str(), "telegram" | "whatsapp")
            && matches!(
                self.state.as_str(),
                "ready" | "pairing" | "confirm" | "checking" | "expired" | "offline"
            )
    }
    fn private_link(&self) -> Option<&str> {
        let name = &self.bot_name;
        if !tag(name, 5, 32) || name.contains('-') {
            return None;
        }
        let link = self.pair_url.as_deref()?;
        let key = link.strip_prefix(&format!("https://t.me/{name}?start="))?;
        tag(key, 1, 64).then_some(link)
    }
    fn instructions(&self, ui: &mut dyn Dialog, id: &str) -> Result<()> {
        match (self.kind.as_str(), self.state.as_str()) {
            (_, "expired") => ui.note(&format!(
                "Pairing expired. Run eva messaging disconnect {id}, then add the bot again."
            )),
            (_, "offline") => {
                ui.note("Connection unavailable. Check the provider and Settings → Messaging.")
            }
            ("telegram", "pairing") => {
                let link = self.private_link().ok_or(CHECK)?;
                ui.note("Open this private link in Telegram and press Start. The link lasts up to ten minutes.")?;
                ui.note(link)?;
                ui.note(&format!(
                    "Then run eva messaging pair {id} to confirm your Telegram ID."
                ))
            }
            ("telegram", "confirm") => ui.note(&format!(
                "Run eva messaging pair {id} to confirm your Telegram ID."
            )),
            ("whatsapp", "checking") => {
                let expected = format!("http://127.0.0.1:4312/webhooks/whatsapp/{}", self.id);
                if self.webhook_url.as_deref() != Some(&expected) {
                    return Err(CHECK);
                }
                ui.note(
                    "Forward only this path through public HTTPS. Keep the rest of Eva private.",
                )?;
                ui.note(&expected)?;
                ui.note("In Meta, verify the callback with your verify token and subscribe to messages. Send /where from the allowed number.")
            }
            (_, "ready") => ui.note(if self.existing {
                "Linked. Send /chat /agents to your bot."
            } else {
                "Connected. Send /agents to choose an assistant or /help for commands."
            }),
            _ => Err(CHECK),
        }
    }
}

impl Report {
    // Display the shortest usable ID, including when two accounts share a prefix.
    fn display_id<'a>(&self, account: &'a Account) -> &'a str {
        let id = &account.id;
        (8..id.len())
            .map(|n| &id[..n])
            .find(|short| {
                !self
                    .accounts
                    .iter()
                    .any(|a| a.id != *id && a.id.starts_with(short))
            })
            .unwrap_or(id)
    }

    fn find(&self, id: &str) -> Result<&Account> {
        let mut hits = self
            .accounts
            .iter()
            .filter(|a| a.valid() && (8..=32).contains(&id.len()) && a.id.starts_with(id));
        let one = hits
            .next()
            .ok_or("Unknown connection ID. Check eva messaging status.")?;
        if hits.next().is_some() {
            return Err(
                "More than one connection matches. Copy the longer ID from eva messaging status.",
            );
        }
        Ok(one)
    }
    fn summary(&self, as_json: bool) -> String {
        let phone = self.device["state"]
            .as_str()
            .filter(|s| matches!(*s, "paired" | "pairing" | "starting" | "stopped"));
        let count = self.device["contacts"].as_array().map_or(0, Vec::len);
        if as_json {
            let accounts:Vec<Value>=self.accounts.iter().filter(|a| a.valid()).map(|a|
                json!({"id":self.display_id(a),"kind":a.kind,"state":a.state,"projects":a.project_ids.len(),"show_progress":a.show_progress,"existing":a.existing})).collect();
            return json!({"can_connect":self.can_connect,"accounts":accounts,"linked_whatsapp":phone.map(|state|json!({"state":state,"allowed":count}))}).to_string();
        }
        let mut lines = vec!["Messaging · private text chats".to_string()];
        if let Some(state) = phone {
            lines.push(format!(
                "Linked WhatsApp · {state} · {count} allowed · eva messaging senders"
            ));
        } else if self.accounts.is_empty() {
            lines.push("No connections yet.".into());
        }
        for a in self.accounts.iter().filter(|a| a.valid()) {
            lines.push(format!(
                "{}  {}  {}  {}  · {} projects",
                self.display_id(a),
                a.kind,
                clean(&a.label),
                a.state,
                a.project_ids.len()
            ));
            if matches!(a.state.as_str(), "pairing" | "confirm" | "checking") {
                lines.push(format!(
                    "  Continue with eva messaging pair {}",
                    self.display_id(a)
                ));
            }
        }
        if self.can_connect {
            lines.push("eva messaging telegram    Pair a bot or link your existing one".into());
            lines.push("eva messaging whatsapp    Connect a WhatsApp Business number".into());
            if !self.accounts.is_empty() {
                lines.push("Use eva messaging projects <id> to choose project access or eva messaging disconnect <id> to remove it.".into());
            }
        } else {
            lines.push(OWNER.into());
        }
        lines.join("\n")
    }
}

fn agree(ui: &mut dyn Dialog, question: &str) -> Result<()> {
    if ui.ask(question, false)?.eq_ignore_ascii_case("yes") {
        Ok(())
    } else {
        Err("Cancelled. Nothing was changed.")
    }
}

fn add(api: &dyn Receiver, ui: &mut dyn Dialog, state: &Report, telegram: bool) -> Result<()> {
    ui.note("One sender can chat with an assistant in Plan mode. No projects are shared by default. Messages go through the provider and can use model credits.")?;
    let kind = if telegram { "telegram" } else { "whatsapp" };
    let body = if telegram && state.legacy_telegram {
        if state.accounts.iter().any(|a| a.existing) {
            return Err("Your existing bot is already linked. Send /chat /help in Telegram.");
        }
        let existing = state
            .existing_telegram
            .as_ref()
            .filter(|e| digits(&e.bot_id) && digits(&e.peer_hint))
            .ok_or("Check the configured Telegram owner and bot in Settings → Messaging.")?;
        ui.note(&format!(
            "Link the existing bot for Telegram user ID {}. Use /chat for questions and /agents or /projects to choose where to work. Ordinary messages keep the bot’s current permissions.",
            existing.peer_hint
        ))?;
        agree(ui, "Is this your Telegram ID? Type yes to link it. ")?;
        json!({"action":"existing","expected_peer":existing.peer_hint,"expected_bot":existing.bot_id,"confirm":true,"project_ids":[]})
    } else {
        if telegram {
            ui.note("Create a dedicated bot with /newbot in Telegram’s BotFather. Keep its token private.")?;
        } else {
            ui.note("Use your Meta app and a WhatsApp Business phone number. You’ll need an HTTPS callback for the exact path Eva provides.")?;
        }
        let label = ui.ask("Connection name (no credentials) > ", false)?;
        if label.is_empty()
            || label.chars().count() > 40
            || clean(&label) != label
            || state
                .accounts
                .iter()
                .any(|a| a.label.eq_ignore_ascii_case(&label))
        {
            return Err("Use a unique name of 1–40 characters without credentials.");
        }
        let mut form = json!({"kind":kind,"label":label,"project_ids":[],"confirm":true});
        if telegram {
            let token = ui.ask("Bot token (hidden) > ", true)?;
            if !token
                .split_once(':')
                .is_some_and(|(bot, key)| digits(bot) && bot.len() <= 20 && tag(key, 20, 128))
            {
                return Err("Check that you pasted the full bot token.");
            }
            form["token"] = json!(token);
        } else {
            let phone = ui.ask("Business phone number ID from Meta > ", false)?;
            let raw = ui.ask(
                "Only your personal sender number, with country code > ",
                false,
            )?;
            let sender = raw.strip_prefix('+').unwrap_or(&raw);
            if !digits(&phone) || !digits(sender) || !(7..=15).contains(&sender.len()) {
                return Err("Use the numeric Business phone ID and your own number with country code, without spaces.");
            }
            form["phone_id"] = json!(phone);
            form["owner_number"] = json!(sender);
            form["token"] = json!(ui.ask("Cloud API access token (hidden) > ", true)?);
            form["app_secret"] = json!(ui.ask("Meta app secret (hidden) > ", true)?);
            let verify=ui.ask("Your separate 24–128 character webhook verify token (hidden, keep a copy for Meta) > ",true)?;
            if !tag(&verify, 24, 128) {
                return Err(
                    "Use 24–128 letters, digits, underscores or hyphens for the verify token.",
                );
            }
            form["verify_token"] = json!(verify);
        }
        agree(
            ui,
            "Do you control this account? Type yes to connect it with no project access. ",
        )?;
        form
    };
    let next = api.request(Some(&body))?;
    let mut created = next.accounts.iter().filter(|a| {
        a.valid()
            && a.kind == kind
            && !state.accounts.iter().any(|old| old.id == a.id)
            && if let Some(label) = body["label"].as_str() {
                a.label == label
            } else {
                a.existing
            }
    });
    let account = created.next().ok_or(CHECK)?;
    if created.next().is_some() {
        return Err(CHECK);
    }
    let id = next.display_id(account);
    ui.note(&format!("Connection {id}"))?;
    account.instructions(ui, id)
}

fn projects(api: &dyn Receiver, ui: &mut dyn Dialog, state: &Report, a: &Account) -> Result<()> {
    if matches!(a.state.as_str(), "pairing" | "confirm" | "expired") {
        return Err("Finish pairing first.");
    }
    ui.note("Choose which projects may share their names, file counts and language summaries. This stops any reply in progress for this connection.")?;
    for (i, p) in state.projects.iter().enumerate() {
        let mark = if a.project_ids.contains(&p.id) {
            "selected"
        } else {
            ""
        };
        ui.note(&format!("  {}  {}  {mark}", i + 1, clean(&p.name)))?;
    }
    let input = ui.ask(
        "Replace access with these numbers, separated by spaces, or type none > ",
        false,
    )?;
    let mut ids = Vec::new();
    if input != "none" {
        for word in input.split_whitespace() {
            let p = word
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| state.projects.get(i))
                .ok_or("Choose project numbers from the list.")?;
            if !ids.contains(&p.id) {
                ids.push(p.id.clone())
            }
        }
        if ids.is_empty() || ids.len() > 32 {
            return Err("Select 1–32 projects or type none.");
        }
    }
    let progress = !ids.is_empty()
        && ui
            .ask(
                "Share Work and Factory counts for these projects? Type yes to share. ",
                false,
            )?
            .eq_ignore_ascii_case("yes");
    ui.note(&format!(
        "{} projects selected. Progress counts {}.",
        ids.len(),
        if progress { "on" } else { "off" }
    ))?;
    agree(ui, "Type yes to save these changes. ")?;
    let response = api.request(Some(
        &json!({"action":"projects","id":a.id,"expected_project_ids":a.project_ids,
        "project_ids":ids,"show_progress":progress,"expected_show_progress":a.show_progress}),
    ))?;
    let actual = response.find(&a.id)?;
    if actual.show_progress != progress
        || actual.project_ids.len() != ids.len()
        || !ids.iter().all(|id| actual.project_ids.contains(id))
    {
        return Err(CHECK);
    }
    ui.note("Project access saved.")
}

fn senders(api: &dyn Receiver, ui: &mut dyn Dialog, device: &Value) -> Result<()> {
    if device["state"] != "paired" {
        return Err("Link a WhatsApp phone in Settings → Messaging first.");
    }
    let mut contacts = device["contacts"].as_array().ok_or(CHECK)?.clone();
    for c in &contacts {
        let n = c["number"]
            .as_str()
            .filter(|s| digits(s) && s.len() >= 7)
            .ok_or(CHECK)?;
        ui.note(&format!(
            "{} · …{}{}{}",
            clean(c["name"].as_str().ok_or(CHECK)?),
            &n[n.len() - 4..],
            if c["can_send"] == true { " · Can send ready PDFs" } else { "" },
            if c["can_choose_bots"] == true { " · Other bots" } else { " · Eva only" }
        ))?;
    }
    match ui
        .ask("Type add, remove, allow-pdf, deny-pdf, allow-bots or deny-bots, or press Enter to finish. ", false)?
        .as_str()
    {
        "" => return Ok(()),
        "add" => {
            let name = ui.ask("Name in chat > ", false)?;
            if !tag(&name, 1, 24) || !name.as_bytes()[0].is_ascii_alphabetic() {
                return Err("Use a short name starting with a letter, without spaces.");
            }
            let raw = ui.ask("Number with country code (hidden) > ", true)?;
            let n = raw.strip_prefix('+').unwrap_or(&raw);
            if !digits(n) || !(7..=15).contains(&n.len()) {
                return Err("Use 7 to 15 digits, including country code.");
            }
            ui.note(&format!(
                "Allow {name} · …{} to chat, use model credits and receive approved PDFs.",
                &n[n.len() - 4..]
            ))?;
            contacts.push(json!({"name":name,"number":n}));
        }
        choice @ ("allow-pdf" | "deny-pdf" | "allow-bots" | "deny-bots") => {
            let name = ui.ask("Saved name > ", false)?;
            let c = contacts.iter_mut().find(|c| c["name"] == name).ok_or("Unknown name.")?;
            if choice == "allow-bots" {
                ui.note("This person can list and switch to other bots. No workspace access.")?;
                c["can_choose_bots"] = json!(true);
            } else if choice == "deny-bots" {
                c.as_object_mut().ok_or(CHECK)?.remove("can_choose_bots");
            } else if choice == "allow-pdf" {
                ui.note("This person can send ready PDFs to any listed person without another approval.")?;
                c["can_send"] = json!(true);
            } else {
                c.as_object_mut().ok_or(CHECK)?.remove("can_send");
            }
        }
        "remove" => {
            let name = ui.ask("Name to remove > ", false)?;
            let i = contacts
                .iter()
                .position(|c| c["name"] == name)
                .ok_or("Unknown name.")?;
            contacts.remove(i);
            if contacts.is_empty() {
                return Err("Keep one person or disconnect in Settings → Messaging.");
            }
        }
        _ => return Err("Unknown choice. Nothing was changed."),
    }
    agree(ui, "Type yes to save and restart this connection. ")?;
    let result = api.request(Some(
        &json!({"action":"phone_senders","id":device["id"],"contacts":contacts,"confirm":true}),
    ))?;
    if result.device["contacts"].as_array() != Some(&contacts) {
        return Err(CHECK);
    }
    ui.note("Saved. Check eva messaging status for the connection.")
}

fn execute(
    api: &dyn Receiver,
    ui: &mut dyn Dialog,
    action: Action,
    interactive: bool,
    as_json: bool,
) -> Result<Option<String>> {
    if !matches!(action, Action::Status) && (as_json || !interactive) {
        return Err(NO_TERMINAL);
    }
    let state = api.request(None)?;
    if matches!(action, Action::Status) {
        return Ok(Some(state.summary(as_json)));
    }
    if !state.can_connect {
        return Err(OWNER);
    }
    match action {
        Action::Status => unreachable!(),
        Action::Senders => senders(api, ui, &state.device)?,
        Action::Telegram => add(api, ui, &state, true)?,
        Action::Whatsapp => add(api, ui, &state, false)?,
        Action::Projects { id } => projects(api, ui, &state, state.find(&id)?)?,
        Action::Disconnect { id } => {
            let a = state.find(&id)?;
            ui.note(&format!(
                "Disconnect {} ({})?",
                clean(&a.label),
                state.display_id(a)
            ))?;
            if a.existing {
                ui.note("Your original Telegram bot will keep working.")?
            }
            agree(ui, "Type yes to disconnect. ")?;
            let after = api.request(Some(&json!({"action":"disconnect","id":a.id})))?;
            if after.accounts.iter().any(|r| r.id == a.id) {
                return Err(CHECK);
            }
            ui.note("Disconnected. Revoke any exposed token with the provider too.")?;
        }
        Action::Pair { id } => {
            let a = state.find(&id)?;
            ui.note(&format!("{} ({})", clean(&a.label), state.display_id(a)))?;
            if a.kind == "telegram" && a.state == "confirm" {
                if !digits(&a.peer_hint) {
                    return Err(CHECK);
                }
                ui.note(&format!(
                    "Telegram user ID {} pressed Start. Check this is your own account.",
                    a.peer_hint
                ))?;
                if ui.ask("Re-enter your Telegram user ID to approve > ", false)? != a.peer_hint {
                    return Err("ID did not match. Nothing was approved.");
                }
                let after = api.request(Some(
                    &json!({"action":"approve","id":a.id,"peer_hint":a.peer_hint}),
                ))?;
                let approved = after.find(&a.id)?;
                approved.instructions(ui, after.display_id(approved))?
            } else {
                a.instructions(ui, state.display_id(a))?
            }
        }
    }
    Ok(None)
}

pub(crate) fn run(args: Args, as_json: bool) -> io::Result<ExitCode> {
    if crate::asking_off::started_by_eva() {
        return crate::emit_error(crate::changes::REFUSED, as_json, 2);
    }
    let api = Local(crate::setup_cmd::daemon_data_dir(
        &RealHost::new().home_dir(),
    ));
    let tty = io::stdin().is_terminal() && io::stderr().is_terminal() && io::stdout().is_terminal();
    match execute(
        &api,
        &mut Terminal,
        args.action.unwrap_or(Action::Status),
        tty,
        as_json,
    ) {
        Ok(Some(msg)) => {
            writeln!(io::stdout(), "{msg}")?;
            Ok(ExitCode::SUCCESS)
        }
        Ok(None) => Ok(ExitCode::SUCCESS),
        Err(message) => crate::emit_error(message, as_json, 1),
    }
}

#[cfg(test)]
mod tests;

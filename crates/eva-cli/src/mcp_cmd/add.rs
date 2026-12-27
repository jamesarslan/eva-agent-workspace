//! `eva mcp add`: connect a tool server from an address, a command, a README's JSON or a name.

use std::collections::BTreeMap;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use clap::Args;
use eva_plugins::connect::{sign_in, understand, Trouble, Understood};
use eva_plugins::access::{Report, Rule};
use eva_plugins::{is_own_service, AccountView, DeleteResult, PluginStore, ProgramLookup, Vault};
use serde_json::{json, Value};

use crate::plugins_cmd::{collect_fields_and_secrets, find_account_any, CliProgramLookup};
use crate::{emit_error, eva_data_dir, out_line, print_json};

#[derive(Args, Debug, Clone)]
pub(crate) struct McpAddArgs {
    /// Name for the connection. The server's own name is used without it.
    #[arg(long)]
    name: Option<String>,

    /// Which server to take when the text names several, counted from 1.
    #[arg(long, value_name = "NUMBER")]
    pick: Option<usize>,

    /// Connect without a question. Needed when Eva cannot ask, for example in a script.
    #[arg(long, short = 'y')]
    yes: bool,

    /// An address, a command, JSON or a name. Without it, the text comes from standard input.
    /// Put the options of `eva` before it.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "LINK|COMMAND|JSON|NAME")]
    what: Vec<String>,
}

pub(super) fn run(args: McpAddArgs, json: bool) -> io::Result<ExitCode> {
    let stdin = io::stdin();
    let text = if args.what.is_empty() {
        let mut text = String::new();
        stdin.lock().read_to_string(&mut text)?;
        text
    } else {
        as_typed(&args.what)
    };
    let can_ask = stdin.is_terminal() && !json;
    let mut store = match PluginStore::open_default(eva_data_dir()) {
        Ok(store) => store,
        Err(e) => return emit_error(&e.to_string(), json, 1),
    };
    match add(&mut store, &args, &text, &CliProgramLookup, Talk { can_ask, quiet: json }, &mut stdin.lock()) {
        Ok(Some(done)) if json => print_json(&done),
        Ok(_) => Ok(ExitCode::SUCCESS),
        Err(problem) => emit_error(&problem, json, 1),
    }
}

pub(super) fn remove(name: &str, json: bool) -> io::Result<ExitCode> {
    let store = match PluginStore::open_default(eva_data_dir()) {
        Ok(store) => store,
        Err(e) => return emit_error(&e.to_string(), json, 1),
    };
    let (account, result) = match remove_from(&store, name) {
        Ok(done) => done,
        Err(problem) => return emit_error(&problem, json, 1),
    };
    if json {
        return print_json(&result);
    }
    out_line(&format!("{} ({})", result.message, account.label))?;
    Ok(ExitCode::SUCCESS)
}

fn remove_from<V: Vault>(store: &PluginStore<V>, name: &str) -> Result<(AccountView, DeleteResult), String> {
    let needle = name.trim();
    if needle.is_empty() {
        return Err("Give the name of the MCP server to remove.".into());
    }
    let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
    let matches: Vec<AccountView> = accounts
        .into_iter()
        .filter(|a| {
            is_own_service(&a.service)
                && (a.id == needle
                    || a.name.eq_ignore_ascii_case(needle)
                    || a.service.eq_ignore_ascii_case(needle)
                    || a.label.eq_ignore_ascii_case(needle)
                    || a.service_label.eq_ignore_ascii_case(needle)
                    || format!("{}/{}", a.service, a.label).eq_ignore_ascii_case(needle)
                    || format!("{}:{}", a.service, a.label).eq_ignore_ascii_case(needle))
        })
        .collect();
    let account = match matches.len() {
        1 => matches.into_iter().next().unwrap(),
        0 => {
            if let Ok(other) = find_account_any(store, needle) {
                return Err(format!(
                    "{} is from the catalogue, not an MCP server you added. Remove it with: eva plugins remove {} {}",
                    other.label, other.service, other.name
                ));
            }
            return Err(format!("No MCP server named '{needle}'. Run `eva plugins list` to see connected servers."));
        }
        _ => {
            let names: Vec<&str> = matches.iter().map(|a| a.name.as_str()).collect();
            return Err(format!(
                "More than one MCP server matches '{needle}': {}. Use its exact name from `eva plugins list`.",
                names.join(", ")
            ));
        }
    };
    let result = store.delete_account(&account.id).map_err(|e| e.to_string())?;
    Ok((account, result))
}

/// The shell took the quotes away. Put them back where a part has a space.
fn as_typed(parts: &[String]) -> String {
    if let [one] = parts {
        return one.clone();
    }
    let quoted = |part: &String| {
        if part.is_empty() || part.contains([' ', '\t', '"', '\'']) {
            format!("'{}'", part.replace('\'', "'\\''"))
        } else {
            part.clone()
        }
    };
    parts.iter().map(quoted).collect::<Vec<_>>().join(" ")
}

fn pick(servers: Vec<Understood>, number: Option<usize>) -> Result<Understood, String> {
    let names: Vec<String> = servers.iter().enumerate().map(|(i, s)| format!("{}. {}", i + 1, s.entry.label)).collect();
    if servers.len() > 1 && number.is_none() {
        return Err(format!("This names {} servers: {}. Choose one with --pick.", names.len(), names.join(", ")));
    }
    number.unwrap_or(1).checked_sub(1).and_then(|at| servers.into_iter().nth(at)).ok_or_else(|| "There is no server with this number.".into())
}

/// Whether questions reach a person, and whether only the result is printed.
#[derive(Clone, Copy)]
struct Talk {
    can_ask: bool,
    quiet: bool,
}

fn yes<R: BufRead>(question: &str, answers: &mut R) -> Result<bool, String> {
    eprint!("{question} [y/N] ");
    let _ = io::stderr().flush();
    let mut answer = String::new();
    answers.read_line(&mut answer).map_err(|e| e.to_string())?;
    Ok(matches!(answer.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// Wait until the person signed in on the page of the app, and connect the server with that.
fn use_browser(server: &mut Understood, offer: sign_in::Offer) -> Result<(), String> {
    let waiting = offer.begin(&server.entry.label, None)?;
    eprintln!("Open this page in a browser on this computer. Eva waits ten minutes.\n{}", waiting.open);
    let signed_in = waiting.finish(Duration::from_secs(600), &AtomicBool::new(false))?;
    server.use_sign_in();
    server.given.insert(sign_in::SLOT.into(), signed_in);
    Ok(())
}

/// Who may use a new connection, what it may do alone, and how to change that.
pub(crate) fn opened(app: &Report, name: &str) -> Vec<String> {
    if !app.fixed.is_empty() {
        return vec![app.fixed.into()];
    }
    let reads = &app.groups[0];
    let mut lines = vec![format!("Eva's agents can use it. {}", in_one_line(app))];
    if reads.rule == Rule::Ask && !reads.tools.is_empty() {
        lines.push(format!("Let the {} that only look run: eva plugins allow {name} reads", crate::plural(reads.tools.len(), "tool", "tools")));
    }
    lines.push(format!("See its tools: eva plugins tools {name}"));
    lines
}

/// What the three groups are set to, in one sentence.
fn in_one_line(app: &Report) -> &'static str {
    match [app.groups[0].rule, app.groups[1].rule, app.groups[2].rule] {
        [Rule::Allow, Rule::Ask, Rule::Ask] => "It reads alone and asks before changes.",
        [Rule::Ask, Rule::Ask, Rule::Ask] => "It asks before each step.",
        _ => "It does what you chose for it.",
    }
}

/// `None` when the person said no.
fn add<V: Vault, R: BufRead>(
    store: &mut PluginStore<V>, args: &McpAddArgs, text: &str, programs: &dyn ProgramLookup, talk: Talk, answers: &mut R,
) -> Result<Option<Value>, String> {
    let Talk { can_ask, quiet } = talk;
    let say = |line: &str| if quiet { Ok(()) } else { out_line(line).map_err(|e| e.to_string()) };
    let mut server = pick(understand(text, store.catalog())?, args.pick)?;
    if server.needs_own_form() {
        #[cfg(feature = "full")]
        return Err(format!("Set up {} in Plugins, where it has its own form.", server.entry.label));
        #[cfg(not(feature = "full"))]
        return Err(crate::plugins_cmd::own_form(&server.entry));
    }
    let mut signed_in = false;
    if let Some(address) = server.sign_in_first().filter(|_| can_ask).map(str::to_string) {
        say(&format!("{}: {address}", server.entry.label))?;
        if yes("Sign in with the browser? With no, Eva asks for a key.", answers)? {
            let offer = sign_in::offered(&address)
                .ok_or("This server offers no sign-in that Eva can use right now. Run the command again and answer no to use a key.")?;
            use_browser(&mut server, offer)?;
            signed_in = true;
        }
    }
    if !signed_in {
        say(&format!("{}: {}", server.entry.label, server.entry.runs(server.entry.reads_only_at_first())))?;
    }
    for note in &server.notes {
        say(&format!("  {note}"))?;
    }
    if let Some(program) = server.entry.missing_launcher(programs) {
        return Err(format!("This server needs {program} on this computer. Install it, then try again."));
    }
    if !args.yes && !signed_in {
        if !can_ask {
            return Err("Check what this starts, then run it again with --yes.".into());
        }
        if !yes("Connect it?", answers)? {
            say("Nothing was connected.")?;
            return Ok(None);
        }
    }

    let label = args.name.clone().unwrap_or_default();
    let mut asked_for_key = false;
    loop {
        // A key that stood in the text needs no question.
        let missing: Vec<_> = server.entry.fields.iter().filter(|f| !server.given.contains_key(&f.slot)).cloned().collect();
        let (fields, secrets) = collect_fields_and_secrets(&missing, &BTreeMap::new(), can_ask, answers)?;
        let account = store.save_understood(&server, &label, &fields, &secrets).map_err(|e| e.to_string())?;
        let trouble = match store.check_connection(&account.id, programs) {
            Ok(tools) => {
                let app = store.open_connection(&account.id).map_err(|e| e.to_string())?.report();
                say(&format!("Connected {} with {}.", account.label, crate::plural(tools.len(), "tool", "tools")))?;
                for line in opened(&app, &account.name) {
                    say(&line)?;
                }
                if is_own_service(&account.service) {
                    let shown = if account.label.contains(char::is_whitespace) { &account.name } else { &account.label };
                    say(&format!("Remove it: eva mcp remove {shown}"))?;
                }
                return Ok(Some(json!({ "account": account.id, "label": account.label, "tools": tools.iter().map(|t| &t.name).collect::<Vec<_>>(), "app": app })));
            }
            Err(trouble) => trouble,
        };
        store.delete_account(&account.id).map_err(|e| e.to_string())?;
        let has_key = account.has.values().any(|has| *has);
        if !matches!(trouble, Trouble::SignIn(_)) || has_key || asked_for_key || !can_ask {
            return Err(trouble.text(has_key));
        }
        asked_for_key = true;
        if let Some(offer) = server.open_address().and_then(sign_in::offered) {
            if yes(&format!("Sign in with the browser at {}?", offer.site()), answers)? {
                use_browser(&mut server, offer)?;
                continue;
            }
        }
        say("This server asks for a key.")?;
        server.ask_for_key();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_plugins::{FakeProgramLookup, MemoryVault};

    fn args(yes: bool) -> McpAddArgs {
        McpAddArgs { name: None, pick: None, yes, what: Vec::new() }
    }

    fn try_add(text: &str, args: &McpAddArgs, can_ask: bool, answer: &str) -> (Result<Option<Value>, String>, usize) {
        let home = tempfile::tempdir().unwrap();
        let mut store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
        let done = add(&mut store, args, text, &FakeProgramLookup::empty(), Talk { can_ask, quiet: true }, &mut answer.as_bytes());
        (done, store.list_accounts(None).unwrap().len())
    }

    #[test]
    fn nothing_starts_before_a_yes() {
        let address = "http://127.0.0.1:9/mcp";
        let (refused, saved) = try_add(address, &args(false), false, "");
        assert!(refused.unwrap_err().contains("--yes") && saved == 0);
        assert_eq!(try_add(address, &args(false), true, "\n"), (Ok(None), 0));
        // Yes was given, nothing answers there, and nothing of it stays.
        let (failed, saved) = try_add(address, &args(true), false, "");
        assert!(failed.is_err() && saved == 0);
    }

    #[test]
    fn an_app_with_a_sign_in_asks_for_that_before_a_key() {
        let home = tempfile::tempdir().unwrap();
        // Nothing answers at this address.
        let shipped = eva_plugins::DEFAULT_CATALOG_JSON.replace("https://mcp.notion.com/mcp", "http://127.0.0.1:9/mcp");
        let mut store = PluginStore::new(home.path(), eva_plugins::Catalog::from_json_str(&shipped).unwrap(), MemoryVault::new());
        let mut ask = |can_ask: bool, answer: &str| {
            add(&mut store, &args(true), "Notion", &FakeProgramLookup::empty(), Talk { can_ask, quiet: true }, &mut answer.as_bytes()).unwrap_err()
        };
        assert!(ask(true, "y\n").contains("offers no sign-in"));
        for (can_ask, answer) in [(true, "n\n"), (false, "")] {
            assert!(ask(can_ask, answer).contains("needs node"), "the key way starts a program");
        }
        assert!(store.list_accounts(None).unwrap().is_empty());
    }

    #[test]
    fn several_servers_need_a_choice_and_a_missing_program_is_named() {
        let both = r#"{"mcpServers":{"one":{"command":"npx","args":["-y","one"]},"two":{"url":"http://127.0.0.1:9/mcp"}}}"#;
        let (asked, _) = try_add(both, &args(true), false, "");
        let asked = asked.unwrap_err();
        assert!(asked.contains("names 2 servers") && asked.contains("--pick"), "{asked}");
        let first = McpAddArgs { pick: Some(1), ..args(true) };
        let (missing, saved) = try_add(both, &first, false, "");
        assert!(missing.unwrap_err().contains("needs ") && saved == 0);
        let none = McpAddArgs { pick: Some(3), ..args(true) };
        assert!(try_add(both, &none, false, "").0.unwrap_err().contains("no server with this number"));
    }

    #[test]
    fn the_parts_of_a_command_become_one_text_again() {
        let parts = |list: &[&str]| as_typed(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(parts(&["https://example.com/mcp"]), "https://example.com/mcp");
        assert_eq!(parts(&["npx", "-y", "demo", "/home/user/my notes", "it's"]), "npx -y demo '/home/user/my notes' 'it'\\''s'");
    }
}

//! Plugin catalogue, account management, and what an app may do
//! (`eva plugins [list|catalogue|tools|allow|ask|off|who|enable-native|enable|disable|test|add|remove]`).

use std::collections::BTreeMap;
use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use eva_mcp::{McpClient, McpToolDef};
use eva_plugins::access::{Access, Report, Rule};
use eva_plugins::known::AccessChange;
use eva_plugins::sort::Group;
#[cfg(feature = "full")]
use eva_plugins::Harness;
use eva_plugins::{
    AccountReadiness, AccountView, DeleteResult, ErrorKind, FieldSpec, OnlyFor, PluginStore,
    PluginSummary, ProgramLookup, ServiceEntry, ServiceReach, Transport, Vault,
};
use serde::Serialize;

use crate::{emit_error, eva_data_dir, out_line, print_json, Style};

#[cfg(feature = "full")]
mod who;

#[derive(Subcommand)]
pub(crate) enum PluginsAction {
    /// List plugin accounts you have added.
    List,

    /// List plugins that can be added, optionally filtered by a word.
    #[command(alias = "catalog")]
    Catalogue {
        /// Optional word to filter plugins by name, category, or description.
        word: Option<String>,
    },

    /// Show what an app may do: its tools that read, that change, and that delete, send or pay.
    Tools {
        /// Saved account name, label, service, or ID.
        account: String,
    },

    /// Also use existing active connections in Eva Native. Keeps agent limits and tool rules.
    EnableNative,

    /// Discover shared OMP tools in all trusted Workbench folders. Requires OMP Chat access.
    OmpFolders {
        /// Saved account name or ID.
        account: String,
        #[arg(value_parser = ["on", "off"])]
        mode: String,
    },

    /// Enable Slack write tools for this account, or switch it back to read-only.
    /// Applies to all users of the connection. Existing tool rules still apply.
    SlackPosting {
        /// Saved Slack account name or ID. Use slack if there is only one.
        account: String,
        #[arg(value_parser = ["on", "off"])]
        mode: String,
    },

    /// Let an app do something without a question.
    Allow(Choice),

    /// Let an app ask before it does something.
    #[command(alias = "disallow")]
    Ask(Choice),

    /// Forbid something to an app. Agents then do not see these tools.
    Off(Choice),

    #[cfg(feature = "full")]
    /// Show or choose which of your agents may use an app.
    Who {
        /// Saved account name, label, service, or ID.
        account: String,

        /// Names of the agents that may use it. No other agent may then.
        #[arg(value_name = "AGENT")]
        agents: Vec<String>,

        /// Every agent whose settings allow it may use it.
        #[arg(long, conflicts_with = "agents")]
        all: bool,
    },

    #[cfg(feature = "full")]
    /// Switch a saved plugin account on for a coding agent (for example: freehand, claude, codex, omp).
    Enable {
        /// Saved account name, label, service, or ID.
        account: String,

        /// Coding agent identifier (for example: freehand, claude, codex, omp, pi, opencode, hermes).
        harness: String,
    },

    #[cfg(feature = "full")]
    /// Switch a saved plugin account off for a coding agent.
    Disable {
        /// Saved account name, label, service, or ID.
        account: String,

        /// Coding agent identifier (for example: freehand, claude, codex, omp, pi, opencode, hermes).
        harness: String,
    },

    /// Check whether a saved plugin account has its settings, credentials, and local launcher ready.
    Test {
        /// Saved account name, label, service, or ID.
        account: String,
    },

    /// Set up a named account for a service. Secrets are read without echo or from stdin.
    Add {
        /// Service identifier from `eva plugins catalogue` (for example: github, linear).
        service: String,

        /// Name for this account (for example: work, personal).
        account_name: String,

        /// Non-secret field values as KEY=VALUE (may be repeated). Never used for secrets.
        #[arg(long = "field", value_name = "KEY=VALUE")]
        fields: Vec<String>,
    },

    /// Remove a saved account and its secrets from the system credential store.
    Remove {
        /// Saved account name from `eva plugins list`, or service identifier from `eva plugins catalogue`.
        service: String,

        /// Saved account name, slug, or ID (optional when the first argument already names the account).
        account_name: Option<String>,
    },
}

#[derive(Args)]
pub(crate) struct Choice {
    /// Saved account name, label, service, or ID.
    account: String,

    /// `reads`, `changes`, `deletes` (all that deletes, sends or pays), or names of single tools.
    #[arg(required_unless_present_any = ["read_only", "all"])]
    what: Vec<String>,

    /// An older name for `reads`.
    #[arg(long = "read-only", hide = true, conflicts_with_all = ["what", "all"])]
    read_only: bool,

    /// An older name for `reads changes deletes`, single tools included.
    #[arg(long, hide = true, conflicts_with = "what")]
    all: bool,
}

/// Program lookup backed by `crate::program_lookup::find_program` so `EVA_NO_FIXED_PATHS=1`
/// is honored for every plugin command.
pub(crate) struct CliProgramLookup;

impl ProgramLookup for CliProgramLookup {
    fn exists(&self, program: &str) -> bool {
        if matches!(program, "gh" | "ntn" | "neptune-memory") {
            return eva_plugins::PathLookup.exists(program);
        }
        #[cfg(windows)]
        if program.eq_ignore_ascii_case("npx") {
            return eva_plugins::PathLookup.exists(program);
        }
        crate::program_lookup::find_program(program).is_some()
    }
}

#[derive(Serialize)]
struct AccountListItem {
    id: String,
    name: String,
    label: String,
    service: String,
    service_label: String,
    ready: bool,
    reach: String,
    needs: Vec<String>,
    /// Switched on, and open for at least one agent.
    on: bool,
    access: Access,
    allowed_tools: Vec<String>,
    enabled_harnesses: Vec<String>,
    /// The only agents, or the only chat, that may use it.
    #[serde(skip_serializing_if = "Option::is_none")]
    only_for: Option<OnlyFor>,
}

#[derive(Serialize)]
struct PluginsListOutput {
    accounts: Vec<AccountListItem>,
    services: Vec<PluginSummary>,
}

#[derive(Serialize)]
struct CatalogueItem {
    id: String,
    label: String,
    category: String,
    summary: String,
    reach: String,
    needs: Vec<String>,
    added: bool,
    needs_key: bool,
}

#[derive(Serialize)]
struct CatalogueOutput {
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<String>,
    services: Vec<CatalogueItem>,
}

#[cfg(feature = "full")]
#[derive(Serialize)]
struct HarnessToggleOutput {
    account: String,
    account_id: String,
    service: String,
    service_label: String,
    harness: String,
    harness_label: String,
    enabled: bool,
    enabled_harnesses: Vec<String>,
}

pub(crate) fn run_plugins(
    action: Option<PluginsAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let store = match PluginStore::open_default(eva_data_dir()) {
        Ok(s) => s,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    match action {
        None | Some(PluginsAction::List) => run_list(&store, json, style),
        Some(PluginsAction::Catalogue { word }) => {
            run_catalogue(&store, word.as_deref(), json, style)
        }
        Some(PluginsAction::Tools { account }) => {
            run_tools(&store, &account, &CliProgramLookup, json, style)
        }
        Some(PluginsAction::OmpFolders { account, mode }) => {
            let on = mode == "on";
            let saved = match store.find_account_any(&account) {
                Ok(saved) => saved,
                Err(err) => return emit_error(&err.to_string(), json, 1),
            };
            if let Err(err) = store.set_omp_all_folders(&saved.id, on) {
                return emit_error(&err.to_string(), json, 1);
            }
            if json {
                return print_json(&serde_json::json!({"account": saved.id, "omp_all_folders": on}));
            }
            out_line(if on {
                "OMP can find this account in every trusted Workbench folder."
            } else {
                "Automatic access across all folders is off. Connected projects keep their settings."
            })?;
            Ok(ExitCode::SUCCESS)
        }
        Some(PluginsAction::SlackPosting { account, mode }) => {
            let on = mode == "on";
            let saved = match slack_posting(&store, &account, on) {
                Ok(saved) => saved,
                Err(why) => return emit_error(&why, json, 1),
            };
            let note = if on {
                "Slack write tools enabled for this connection. The app needs chat:write. Reinstall it in Slack after adding that scope. Check tool rules and reopen your CLI chat. No message was sent."
            } else {
                "Slack is read-only for new turns. No message was sent."
            };
            if json {
                return print_json(&serde_json::json!({"account": saved.id, "read_only": saved.read_only, "message": note}));
            }
            out_line(note)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(PluginsAction::EnableNative) => {
            let count = match enable_native(&store, &crate::base::resolve_eva_home()) {
                Ok(count) => count,
                Err(why) => return emit_error(&why, json, 1),
            };
            if json {
                return print_json(&serde_json::json!({"enabled": count}));
            }
            out_line(&match count {
                0 => "No more active connections to add to Eva Native.".into(),
                1 => "Added one connection to Eva Native.".into(),
                _ => format!("Added {count} connections to Eva Native."),
            })?;
            out_line("Agent limits and tool rules stay in place.")?;
            Ok(ExitCode::SUCCESS)
        }
        Some(PluginsAction::Allow(choice)) => run_choice(&store, &choice, Rule::Allow, json, style),
        Some(PluginsAction::Ask(choice)) => run_choice(&store, &choice, Rule::Ask, json, style),
        Some(PluginsAction::Off(choice)) => run_choice(&store, &choice, Rule::Off, json, style),
        #[cfg(feature = "full")]
        Some(PluginsAction::Who { account, agents, all }) => who::run(&store, &account, &agents, all, json),
        #[cfg(feature = "full")]
        Some(PluginsAction::Enable { account, harness }) => {
            run_harness_toggle(&store, &account, &harness, true, json, style)
        }
        #[cfg(feature = "full")]
        Some(PluginsAction::Disable { account, harness }) => {
            run_harness_toggle(&store, &account, &harness, false, json, style)
        }
        Some(PluginsAction::Test { account }) => {
            run_test(&store, &account, &CliProgramLookup, json, style)
        }
        Some(PluginsAction::Add {
            service,
            account_name,
            fields,
        }) => {
            let stdin = io::stdin();
            let is_tty = stdin.is_terminal();
            let mut reader = stdin.lock();
            run_add(
                &store,
                &service,
                &account_name,
                &fields,
                is_tty,
                &mut reader,
                json,
                style,
            )
        }
        Some(PluginsAction::Remove {
            service,
            account_name,
        }) => run_remove(&store, &service, account_name.as_deref(), json),
    }
}

pub(crate) fn describe_reach(entry: Option<&ServiceEntry>, read_only: bool) -> (String, Vec<String>) {
    let Some(entry) = entry else {
        return ("unknown".to_string(), Vec::new());
    };
    match entry.reach(read_only) {
        ServiceReach::Hosted { .. } => ("hosted".to_string(), Vec::new()),
        ServiceReach::Local { command, needs, .. } => {
            let text = if needs.is_empty() {
                format!("program on this computer ({command})")
            } else {
                format!("program on this computer (needs {})", needs.join(", "))
            };
            (text, needs)
        }
        ServiceReach::NotAToolServer => ("not a tool server".to_string(), Vec::new()),
    }
}

fn slack_posting<V: Vault>(store: &PluginStore<V>, query: &str, on: bool) -> Result<AccountView, String> {
    let account = find_account_any(store, query)?;
    if account.service != "slack" {
        return Err("Choose a built-in Slack connection from eva plugins list.".into());
    }
    let read_only = !on;
    if account.read_only == read_only {
        return Ok(account);
    }
    store.set_read_only(&account.id, read_only).map_err(|e| e.to_string())
}

fn enable_native<V: Vault>(store: &PluginStore<V>, runtime: &std::path::Path) -> Result<usize, String> {
    let policy = crate::plugin_bridge::EvaPluginPolicy::read(store.data_dir(), runtime)?;
    store.enable_native(|a| !only_with_the_workspace(&a.service) && policy.allows(Some(&a.id))
        && (a.service != "firecrawl-local" || policy.web_enabled)).map_err(|e| e.to_string())
}

fn build_list_output<V: Vault>(store: &PluginStore<V>) -> Result<PluginsListOutput, String> {
    let services = store.list_plugins().map_err(|e| e.to_string())?;
    let raw_accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
    let accounts = raw_accounts
        .into_iter()
        .map(|acc| {
            let entry = acc.entry(store.catalog());
            let (reach, needs) = describe_reach(entry, acc.read_only);
            let enabled_harnesses = enabled_harnesses_of(&acc);
            AccountListItem {
                id: acc.id,
                name: acc.name,
                label: acc.label,
                service: acc.service,
                service_label: acc.service_label,
                ready: acc.ready,
                reach,
                needs,
                on: !acc.enabled.paused && acc.enabled.eva != Some(false),
                access: acc.access,
                allowed_tools: acc.allowed_tools,
                enabled_harnesses,
                only_for: acc.enabled.only_for,
            }
        })
        .collect();
    Ok(PluginsListOutput { accounts, services })
}

fn groups_in_a_line(access: &Access) -> String {
    let word = |group| access.group(group).label();
    format!("Reads: {}, Changes: {}, Deletes, sends or pays: {}", word(Group::Reads), word(Group::Changes), word(Group::Danger))
}

fn format_list_plain(output: &PluginsListOutput, style: &Style) -> Vec<String> {
    if output.accounts.is_empty() {
        return vec![
            "No plugin accounts added yet. Catalogue: `eva plugins catalogue` and `eva plugins add`. Own MCP server: `eva mcp add`."
                .to_string(),
        ];
    }
    let name_w = output
        .accounts
        .iter()
        .map(|a| a.name.len())
        .max()
        .unwrap_or(0);
    let svc_w = output
        .accounts
        .iter()
        .map(|a| a.service_label.len())
        .max()
        .unwrap_or(0);
    let reach_w = output
        .accounts
        .iter()
        .map(|a| a.reach.len())
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(output.accounts.len());
    for acc in &output.accounts {
        let does = if acc.on { groups_in_a_line(&acc.access) } else { "off".into() };
        let mut status_suffix = match acc.only_for {
            Some(OnlyFor::Agents(_)) if acc.on => "  (only some agents)".to_string(),
            Some(OnlyFor::Chat { .. }) if acc.on => "  (only one chat)".to_string(),
            _ => String::new(),
        };
        if !acc.ready {
            status_suffix += &format!("  {}", style.yellow("(incomplete)"));
        }
        lines.push(format!(
            "{:<name_w$}  {:<svc_w$}  {:<reach_w$}  {}{}",
            acc.name, acc.service_label, acc.reach, does, status_suffix
        ));
    }
    let has_own = output.accounts.iter().any(|a| eva_plugins::is_own_service(&a.service));
    let has_cat = output.accounts.iter().any(|a| !eva_plugins::is_own_service(&a.service));
    let mut hints = Vec::new();
    if has_cat {
        hints.push("Remove a plugin: eva plugins remove <name>");
    }
    if has_own {
        hints.push("Remove your own MCP server: eva mcp remove <name>");
    }
    if !hints.is_empty() {
        lines.push(style.dim(&hints.join(" · ")));
    }
    lines
}

fn run_list<V: Vault>(store: &PluginStore<V>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let output = match build_list_output(store) {
        Ok(o) => o,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    if json {
        return print_json(&output);
    }
    for line in format_list_plain(&output, style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Apps that need a part of the whole Eva: her page, her factories or the programs beside her.
#[cfg(not(feature = "full"))]
const OF_THE_WORKSPACE: [&str; 8] =
    ["eva-browser", "firecrawl-local", "imap", "my-chrome", "workbench-browser", "workbench-notify", "workbench-voice", "workbench-workboard"];

#[cfg(feature = "full")]
fn only_with_the_workspace(_service: &str) -> bool {
    false
}

#[cfg(not(feature = "full"))]
fn only_with_the_workspace(service: &str) -> bool {
    OF_THE_WORKSPACE.contains(&service)
}

/// Where an app is set up that `eva mcp add` cannot connect.
#[cfg(not(feature = "full"))]
pub(crate) fn own_form(app: &ServiceEntry) -> String {
    if only_with_the_workspace(&app.id) {
        return format!("{} works only in the whole Eva workspace.", app.label);
    }
    format!("Set up {} with: eva plugins add {} NAME", app.label, app.id)
}

fn build_catalogue_output<V: Vault>(
    store: &PluginStore<V>,
    word: Option<&str>,
) -> Result<CatalogueOutput, String> {
    let query = word
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let needle = query.as_deref().map(str::to_ascii_lowercase);

    let summaries = store.list_plugins().map_err(|e| e.to_string())?;
    let mut services = Vec::new();
    for svc in summaries {
        if only_with_the_workspace(&svc.id) {
            continue;
        }
        if let Some(ref q) = needle {
            let matches = svc.id.to_ascii_lowercase().contains(q)
                || svc.label.to_ascii_lowercase().contains(q)
                || svc.category.to_ascii_lowercase().contains(q)
                || svc.summary.to_ascii_lowercase().contains(q);
            if !matches {
                continue;
            }
        }
        let entry = store.catalog().get(&svc.id);
        let (reach, needs) = describe_reach(entry, false);
        services.push(CatalogueItem {
            id: svc.id,
            label: svc.label,
            category: svc.category,
            summary: svc.summary,
            reach,
            needs,
            added: svc.added,
            needs_key: svc.needs_key,
        });
    }
    Ok(CatalogueOutput { query, services })
}

fn format_catalogue_plain(output: &CatalogueOutput, _style: &Style) -> Vec<String> {
    if output.services.is_empty() {
        return match output.query.as_deref() {
            Some(q) => vec![format!("No plugins in the catalogue match '{q}'.")],
            None => vec!["No plugin services in the catalogue.".to_string()],
        };
    }
    let id_w = output
        .services
        .iter()
        .map(|s| s.id.len())
        .max()
        .unwrap_or(0);
    let lbl_w = output
        .services
        .iter()
        .map(|s| s.label.len())
        .max()
        .unwrap_or(0);
    output
        .services
        .iter()
        .map(|svc| format!("{:<id_w$}  {:<lbl_w$}  {}", svc.id, svc.label, svc.summary))
        .collect()
}

fn run_catalogue<V: Vault>(
    store: &PluginStore<V>,
    word: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let output = match build_catalogue_output(store, word) {
        Ok(o) => o,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    if json {
        return print_json(&output);
    }
    for line in format_catalogue_plain(&output, style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Resolve a user-supplied account reference across all added plugin accounts.
///
/// Uses [`PluginStore::find_account_any`] first (exact 16-hex ID, account slug `name`, or unique
/// `service` slug), then falls back to matching account `label`, `service/label`, or `service:label`.
pub(crate) fn find_account_any<V: Vault>(
    store: &PluginStore<V>,
    query: &str,
) -> Result<AccountView, String> {
    let needle = query.trim();
    if needle.is_empty() {
        return Err("Plugin account name cannot be empty.".to_string());
    }
    match store.find_account_any(needle) {
        Ok(found) => return Ok(found),
        Err(err) if err.kind() == ErrorKind::NoAccount => {}
        Err(err) => return Err(err.to_string()),
    }

    let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
    if accounts.is_empty() {
        return Err(
            "No plugin accounts are added yet. Run `eva plugins catalogue` to see what can be added."
                .to_string(),
        );
    }

    // Match label, service/label, or service:label.
    let matches: Vec<AccountView> = accounts
        .into_iter()
        .filter(|a| {
            let slash = format!("{}/{}", a.service, a.label);
            let colon = format!("{}:{}", a.service, a.label);
            a.label.eq_ignore_ascii_case(needle)
                || slash.eq_ignore_ascii_case(needle)
                || colon.eq_ignore_ascii_case(needle)
        })
        .collect();

    match matches.len() {
        0 => Err(format!(
            "No plugin account named '{needle}'. Run `eva plugins` to see added accounts."
        )),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => {
            let names: Vec<&str> = matches.iter().map(|a| a.name.as_str()).collect();
            Err(format!(
                "More than one plugin account matches '{needle}': {}. Use the exact account name.",
                names.join(", ")
            ))
        }
    }
}

fn enabled_harnesses_of(view: &AccountView) -> Vec<String> {
    view.enabled
        .harnesses
        .iter()
        .filter_map(|(k, v)| (*v).then(|| k.clone()))
        .collect()
}

#[cfg(feature = "full")]
fn parse_harness_arg(raw: &str) -> Result<Harness, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "Choose a coding agent: {}.",
            Harness::ALL
                .iter()
                .map(|h| h.id())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if let Ok(h) = Harness::parse(trimmed) {
        return Ok(h);
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Ok(h) = Harness::parse(&lower) {
        return Ok(h);
    }
    Err(format!(
        "Unknown coding agent '{trimmed}'. Choose one of: {}.",
        Harness::ALL
            .iter()
            .map(|h| h.id())
            .collect::<Vec<_>>()
            .join(", ")
    ))
}

#[cfg(feature = "full")]
fn run_harness_toggle<V: Vault>(
    store: &PluginStore<V>,
    account_query: &str,
    harness_raw: &str,
    enabled: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let harness = match parse_harness_arg(harness_raw) {
        Ok(h) => h,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    let account = match find_account_any(store, account_query) {
        Ok(a) => a,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let updated = match store.set_harness_enabled(&account.id, harness, enabled) {
        Ok(v) => v,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let out = HarnessToggleOutput {
        account: updated.name.clone(),
        account_id: updated.id.clone(),
        service: updated.service.clone(),
        service_label: updated.service_label.clone(),
        harness: harness.id().to_string(),
        harness_label: harness.label().to_string(),
        enabled,
        enabled_harnesses: enabled_harnesses_of(&updated),
    };

    if json {
        return print_json(&out);
    }

    let verb = if enabled { "Enabled" } else { "Disabled" };
    out_line(&style.green(&format!(
        "{verb} '{}' ({}) for {}.",
        out.account, out.service_label, out.harness_label
    )))?;
    if enabled && !harness.delivers() {
        out_line(&style.dim(harness.note()))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn transport_label(transport: Transport) -> &'static str {
    match transport {
        Transport::Stdio => "local program (stdio)",
        Transport::Http => "hosted service (HTTP)",
        Transport::None => "credentials only",
    }
}

fn format_readiness_plain(readiness: &AccountReadiness, style: &Style) -> Vec<String> {
    let mut lines = Vec::new();
    let badge = if readiness.ready {
        style.green("Ready")
    } else {
        style.yellow("Not ready")
    };
    lines.push(format!(
        "{badge}: {} ({}, {})",
        readiness.summary,
        readiness.account_name,
        transport_label(readiness.transport)
    ));
    for issue in &readiness.issues {
        if issue != &readiness.summary {
            lines.push(format!("  - {issue}"));
        }
    }
    lines
}

fn run_test<V: Vault>(
    store: &PluginStore<V>,
    account_query: &str,
    programs: &dyn ProgramLookup,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let account = match find_account_any(store, account_query) {
        Ok(a) => a,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let readiness = match store.test_account_ready(&account.id, programs) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        let code = print_json(&readiness)?;
        if code != ExitCode::SUCCESS {
            return Ok(code);
        }
        return Ok(if readiness.ready {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        });
    }

    for line in format_readiness_plain(&readiness, style) {
        out_line(&line)?;
    }
    if let Some(tested) = account.tested.filter(|tested| readiness.ready && !tested.why.is_empty()) {
        let help = if tested.refused_key { " Remove it and add it again with the new key." } else { "" };
        out_line(&format!("The last connection test failed. {}{help}", tested.why))?;
    }
    Ok(if readiness.ready {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

pub(crate) fn fetch_account_tools<V: Vault>(
    store: &PluginStore<V>,
    account: &AccountView,
    programs: &dyn ProgramLookup,
) -> Result<Vec<McpToolDef>, String> {
    // Lists tools without calling one, so the signed-in Chrome is not contacted.
    let config = store
        .attended_mcp_config(&account.id, programs)
        .map_err(|e| e.to_string())?;

    let client = McpClient::connect(&config).map_err(|err| {
        format!(
            "Could not start plugin '{}' ({}): {}",
            account.name, account.service_label, err.about(&account.service_label)
        )
    })?;

    let tools_res = client.list_tools().map_err(|err| {
        format!(
            "Could not list tools for plugin '{}' ({}): {}",
            account.name, account.service_label, err.about(&account.service_label)
        )
    });
    let _ = client.shutdown();
    tools_res
}

/// A person at this terminal reads this, and not a script or an agent.
fn a_person_looks(json: bool) -> bool {
    !json && io::stdout().is_terminal() && !crate::asking_off::started_by_eva()
}

fn run_tools<V: Vault>(
    store: &PluginStore<V>,
    account_query: &str,
    programs: &dyn ProgramLookup,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let listed = find_account_any(store, account_query).and_then(|account| {
        let defs = fetch_account_tools(store, &account, programs)?;
        store.saw_tools(&account.id, &defs).map(|app| (account, app.report())).map_err(|e| e.to_string())
    });
    let (account, report) = match listed {
        Ok(listed) => listed,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    if json {
        return print_json(&report);
    }
    if account.service == "slack" && account.read_only {
        out_line("Slack is read-only. To enable write tools, use eva plugins slack-posting ACCOUNT on with this account’s ID. The Slack app needs chat:write.")?;
    }
    for line in format_report_plain(&report, style) {
        out_line(&line)?;
    }
    if a_person_looks(json) {
        // New and changed tools were marked above, so they need no mark the next time.
        let seen = report.groups.iter().flat_map(|g| &g.tools).filter(|t| !t.fresh.is_empty()).map(|t| (t.name.clone(), t.print.clone()));
        let _ = store.change_access(&account.id, &AccessChange { seen: seen.collect(), ..AccessChange::default() });
    }
    Ok(ExitCode::SUCCESS)
}

/// The three groups with their tools, in the words of the page.
fn format_report_plain(report: &Report, style: &Style) -> Vec<String> {
    let mut lines = vec![format!("{} · {}{}", report.service_label, report.label, if report.on { "" } else { " (off)" })];
    if !report.fixed.is_empty() {
        lines.push(report.fixed.into());
        return lines;
    }
    let width = report.groups.iter().flat_map(|g| &g.tools).map(|t| t.name.chars().count()).max().unwrap_or(0);
    for group in &report.groups {
        lines.push(String::new());
        lines.push(format!("{}: {}", group.label, coloured(group.rule, style)));
        if group.tools.is_empty() {
            lines.push(style.dim("  No tools."));
        }
        for tool in &group.tools {
            let mut about: Vec<String> = Vec::new();
            if tool.rule != group.rule {
                about.push(coloured(tool.rule, style));
            }
            match tool.fresh {
                "new" => about.push(style.yellow("New")),
                "changed" => about.push(style.yellow("Changed")),
                _ => {}
            }
            let told = if tool.note.is_empty() { &tool.summary } else { &tool.note };
            about.push(cut(told, 100));
            lines.push(format!("  {:<width$}  {}", tool.name, about.join("  ")).trim_end().to_string());
        }
    }
    lines
}

fn coloured(rule: Rule, style: &Style) -> String {
    match rule {
        Rule::Allow => style.green(rule.label()),
        Rule::Ask => rule.label().into(),
        Rule::Off => style.dim(rule.label()),
    }
}

fn cut(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.into();
    }
    let short: String = text.chars().take(chars - 3).collect();
    format!("{}...", short.trim_end())
}

fn group_named(word: &str) -> Option<Group> {
    match word.to_ascii_lowercase().as_str() {
        "reads" => Some(Group::Reads),
        "changes" => Some(Group::Changes),
        "deletes" | "sends" | "pays" => Some(Group::Danger),
        _ => None,
    }
}

/// `eva plugins allow`, `ask` and `off`.
fn run_choice<V: Vault>(store: &PluginStore<V>, choice: &Choice, rule: Rule, json: bool, style: &Style) -> io::Result<ExitCode> {
    let changed = find_account_any(store, &choice.account).and_then(|account| {
        let app = store.app(&account.id).map_err(|e| e.to_string())?;
        let mut change = AccessChange::default();
        if choice.read_only {
            change.groups.insert(Group::Reads, rule);
        }
        if choice.all {
            change.groups.extend(Group::ALL.map(|group| (group, rule)));
            change.tools.extend(app.account.access.tools.keys().map(|name| (name.clone(), None)));
        }
        for word in &choice.what {
            if let Some(group) = group_named(word) {
                change.groups.insert(group, rule);
            } else if app.known.listed.is_empty() || app.known.tool(word).is_some() || app.account.access.tools.contains_key(word) {
                change.tools.insert(word.clone(), Some(rule));
            } else {
                return Err(format!("{} has no tool named '{word}'. See them with `eva plugins tools {}`.", account.label, account.name));
            }
        }
        store.change_access(&account.id, &change).map(|app| (app, change)).map_err(|e| e.to_string())
    });
    let (app, change) = match changed {
        Ok(done) => done,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    if json {
        return print_json(&app.report());
    }
    let groups = change.groups.keys().map(|group| group.label().to_string());
    let tools = change.tools.iter().filter(|(_, rule)| rule.is_some()).map(|(name, _)| name.clone());
    for what in groups.chain(tools) {
        out_line(&format!("{} · {}: {}", app.account.label, what, coloured(rule, style)))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn parse_field_args(raw_fields: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for item in raw_fields {
        let Some((k, v)) = item.split_once('=') else {
            return Err(format!("Invalid --field value '{item}'. Use KEY=VALUE."));
        };
        let key = k.trim();
        if key.is_empty() {
            return Err(format!(
                "Invalid --field value '{item}'. Field name cannot be empty."
            ));
        }
        map.insert(key.to_string(), v.to_string());
    }
    Ok(map)
}

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

fn read_secret_tty(prompt: &str) -> Result<String, String> {
    let mut err = io::stderr();
    write!(err, "{prompt}").map_err(|e| format!("Could not write prompt: {e}"))?;
    err.flush()
        .map_err(|e| format!("Could not flush prompt: {e}"))?;

    let _guard = RawModeGuard::enter()
        .map_err(|e| format!("Could not turn off terminal echo: {e}"))?;

    let mut value = String::new();
    loop {
        let ev = event::read().map_err(|e| format!("Could not read secret from terminal: {e}"))?;
        if let Event::Key(key) = ev {
            let key = eva_tui::with_alt_gr(key);
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match key.code {
                KeyCode::Enter => {
                    drop(_guard);
                    let _ = writeln!(io::stderr());
                    return Ok(value);
                }
                KeyCode::Backspace => {
                    value.pop();
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    drop(_guard);
                    let _ = writeln!(io::stderr());
                    return Err("Cancelled.".to_string());
                }
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    drop(_guard);
                    let _ = writeln!(io::stderr());
                    return Ok(value);
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    value.push(c);
                }
                _ => {}
            }
        }
    }
}

fn read_line_trimmed<R: BufRead>(reader: &mut R) -> Result<Option<String>, String> {
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("Could not read input: {e}"))?;
    if n == 0 {
        return Ok(None);
    }
    while line.ends_with(['\n', '\r']) {
        line.pop();
    }
    Ok(Some(line))
}

pub(crate) fn collect_fields_and_secrets<R: BufRead>(
    field_specs: &[FieldSpec],
    cli_fields: &BTreeMap<String, String>,
    is_tty: bool,
    reader: &mut R,
) -> Result<(BTreeMap<String, String>, BTreeMap<String, String>), String> {
    for key in cli_fields.keys() {
        match field_specs.iter().find(|f| f.slot == *key) {
            Some(spec) if spec.secret => {
                return Err(format!(
                    "Secret '{}' must never be passed on the command line. Provide it at the prompt or via standard input.",
                    spec.slot
                ));
            }
            Some(_) => {}
            None => {
                return Err(format!("Unknown field '{key}' for this service."));
            }
        }
    }

    let mut fields = BTreeMap::new();
    for spec in field_specs.iter().filter(|f| !f.secret) {
        if let Some(val) = cli_fields.get(&spec.slot) {
            fields.insert(spec.slot.clone(), val.clone());
        } else if let Some(def) = &spec.default {
            fields.insert(spec.slot.clone(), def.clone());
        } else if spec.required {
            if is_tty {
                let mut err = io::stderr();
                let _ = write!(err, "{}: ", spec.label);
                let _ = err.flush();
                let val = read_line_trimmed(reader)?.unwrap_or_default();
                if val.trim().is_empty() {
                    return Err(format!("{} is required.", spec.label));
                }
                fields.insert(spec.slot.clone(), val);
            } else {
                return Err(format!(
                    "Missing required setting '{}'. Pass --field {}=<value>.",
                    spec.label, spec.slot
                ));
            }
        }
    }

    let mut secrets = BTreeMap::new();
    for spec in field_specs.iter().filter(|f| f.secret) {
        let value = if is_tty {
            read_secret_tty(&format!("{} (hidden): ", spec.label))?
        } else {
            read_line_trimmed(reader)?.unwrap_or_default()
        };
        if value.is_empty() {
            if spec.required {
                return Err(format!("{} is required.", spec.label));
            }
        } else {
            secrets.insert(spec.slot.clone(), value);
        }
    }

    Ok((fields, secrets))
}

#[allow(clippy::too_many_arguments)]
fn run_add<V: Vault, R: BufRead>(
    store: &PluginStore<V>,
    service: &str,
    account_name: &str,
    raw_fields: &[String],
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let Some(entry) = store.catalog().get(service) else {
        return emit_error(eva_plugins::NO_SERVICE, json, 1);
    };
    if only_with_the_workspace(&entry.id) {
        return emit_error(&format!("{} works only in the whole Eva workspace.", entry.label), json, 1);
    }

    let cli_fields = match parse_field_args(raw_fields) {
        Ok(m) => m,
        Err(msg) => return emit_error(&msg, json, 2),
    };

    let (fields, secrets) =
        match collect_fields_and_secrets(&entry.fields, &cli_fields, is_tty, reader) {
            Ok(pair) => pair,
            Err(msg) => return emit_error(&msg, json, 1),
        };

    let view = match store.save_account(service, account_name, &fields, &secrets, None, &[]) {
        Ok(v) => v,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let app = match store.open_connection(&view.id) {
        Ok(app) => app,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&app.account);
    }

    let status = if view.ready {
        style.green("ready")
    } else {
        style.yellow("saved (missing required settings)")
    };
    out_line(&format!(
        "Saved {} account '{}' ({}): {}.",
        view.service_label, view.label, view.name, status
    ))?;
    for line in crate::mcp_cmd::opened(&app.report(), &view.name) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn find_account_for_service<V: Vault>(
    store: &PluginStore<V>,
    service: &str,
    account_name: &str,
) -> Result<AccountView, String> {
    let needle = account_name.trim();
    let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
    let matches: Vec<AccountView> = accounts
        .into_iter()
        .filter(|a| {
            a.service == service
                && (a.label.eq_ignore_ascii_case(needle)
                    || a.name.eq_ignore_ascii_case(needle)
                    || a.id == needle)
        })
        .collect();
    match matches.len() {
        0 => Err(format!(
            "No {service} account named '{needle}'. Run `eva plugins` to see saved accounts."
        )),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => Err(format!(
            "More than one {service} account matches '{needle}'. Use its exact ID."
        )),
    }
}

fn run_remove<V: Vault>(
    store: &PluginStore<V>,
    service: &str,
    account_name: Option<&str>,
    json: bool,
) -> io::Result<ExitCode> {
    let account = match account_name {
        Some(name) => find_account_for_service(store, service, name),
        None => find_account_any(store, service),
    };
    let account = match account {
        Ok(a) => a,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let result: DeleteResult = match store.delete_account(&account.id) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&result);
    }

    out_line(&format!(
        "{} ({} / {})",
        result.message, account.service_label, account.label
    ))?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_plugins::MemoryVault;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "eva-plugins-cmd-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn slack_posting_is_reversible_and_never_switches_a_different_account() {
        let dir = TempDir::new("slack-posting");
        let store = PluginStore::with_default_catalog(&dir.0, MemoryVault::new()).unwrap();
        let other = store.save_unassigned_account("context7", "Docs", &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert!(slack_posting(&store, &other.id, true).is_err());
        let add = |name| store.save_account("slack", name, &BTreeMap::new(),
            &BTreeMap::from([("bot_token".into(), "demo".into())]), None, &[]).unwrap();
        let first = add("One");
        let second = add("Two");
        assert!(first.read_only && second.read_only);
        assert!(slack_posting(&store, "slack", true).is_err());
        let saved = slack_posting(&store, &first.id, true).unwrap();
        assert!(!saved.read_only);
        assert_eq!(saved.access, first.access);
        assert!(store.account(&second.id).unwrap().read_only);
        assert!(slack_posting(&store, &first.id, false).unwrap().read_only);
    }

    #[test]
    fn enable_native_keeps_the_terminal_allowlist() {
        let dir = TempDir::new("native");
        let store = PluginStore::with_default_catalog(&dir.0, MemoryVault::new()).unwrap();
        let add = |name| {
            let account = store.save_unassigned_account("context7", name, &BTreeMap::new(), &BTreeMap::new()).unwrap();
            store.set_account_engines(&account.id, false, &[eva_plugins::Harness::Codex].into()).unwrap();
            account.id
        };
        let (first, second) = (add("One"), add("Two"));
        fs::write(dir.0.join(crate::base::CONFIG_FILE_NAME), format!("[agents.eva]\nplugins = ['{first}']")).unwrap();
        assert_eq!(enable_native(&store, &dir.0).unwrap(), 1);
        assert!(store.account(&first).unwrap().enabled.eva.unwrap());
        assert!(!store.account(&second).unwrap().enabled.eva.unwrap());
        assert_eq!(enable_native(&store, &dir.0).unwrap(), 0);
    }

    #[test]
    fn add_list_and_remove_with_memory_vault_never_leaks_secret() {
        let dir = TempDir::new("roundtrip");
        let store = PluginStore::with_default_catalog(&dir.0, MemoryVault::new())
            .expect("create store with default catalog");
        let entry = store.catalog().get("github").expect("github service");

        let secret = "demo_secret_token_never_print_987654";
        let mut input = Cursor::new(format!("{secret}\n"));
        let (fields, secrets) =
            collect_fields_and_secrets(&entry.fields, &BTreeMap::new(), false, &mut input)
                .expect("collect secret from stdin");
        assert!(fields.is_empty());
        assert_eq!(secrets.get("token").map(String::as_str), Some(secret));

        let view = store
            .save_account("github", "Work", &fields, &secrets, None, &[])
            .expect("save account");
        assert!(view.ready);

        // Secret must be in MemoryVault and nowhere in integrations.json or JSON views.
        assert_eq!(store.vault().items().len(), 1);
        let disk_json = fs::read_to_string(store.store_path()).expect("read integrations.json");
        assert!(!disk_json.contains(secret), "secret leaked to disk");

        let view_json = serde_json::to_string(&view).expect("serialize view");
        assert!(!view_json.contains(secret), "secret leaked to AccountView JSON");

        let list_out = build_list_output(&store).expect("list output");
        assert_eq!(list_out.accounts.len(), 1);
        assert_eq!(list_out.accounts[0].reach, "hosted");
        assert!(list_out.accounts[0].allowed_tools.is_empty());
        let gh = list_out
            .services
            .iter()
            .find(|s| s.id == "github")
            .expect("github summary");
        assert!(gh.added);
        assert!(!gh.needs_key);

        let list_json = serde_json::to_string(&list_out).expect("serialize list");
        assert!(!list_json.contains(secret), "secret leaked to list JSON");

        let plain_lines = format_list_plain(&list_out, &Style { color: false });
        let plain_text = plain_lines.join("\n");
        assert!(plain_text.contains("github-work"), "expected account in list:\n{plain_text}");
        assert!(plain_text.contains("GitHub"), "expected plugin name in list:\n{plain_text}");
        assert!(plain_text.contains("hosted"), "expected reach in list:\n{plain_text}");
        assert!(
            plain_text.contains("Reads: Ask, Changes: Ask, Deletes, sends or pays: Ask"),
            "expected what it may do:\n{plain_text}"
        );
        assert!(!plain_text.contains(secret), "secret leaked to plain list");

        // Catalogue filtering works case-insensitively.
        let cat = build_catalogue_output(&store, Some("git")).expect("catalogue");
        assert!(cat.services.iter().any(|s| s.id == "github"));
        // The agent alone offers nothing that starts a program it does not have.
        #[cfg(not(feature = "full"))]
        {
            let all = build_catalogue_output(&store, None).unwrap().services;
            assert!(all.len() > 20 && OF_THE_WORKSPACE.iter().all(|id| store.catalog().get(id).is_some() && all.iter().all(|app| app.id != *id)));
            let mut none = std::io::empty();
            let style = Style { color: false };
            assert_ne!(run_add(&store, "workbench-notify", "me", &[], false, &mut none, false, &style).unwrap(), ExitCode::SUCCESS);
        }
        let cat_plain = format_catalogue_plain(&cat, &Style { color: false });
        assert!(cat_plain.iter().all(|line| !line.contains('\n')));

        // Remove by service and label.
        let found = find_account_for_service(&store, "github", "work").expect("find account");
        let deleted = store.delete_account(&found.id).expect("delete account");
        assert!(deleted.removed);
        assert!(deleted.secrets_removed);
        assert!(store.vault().items().is_empty());
        assert!(store.list_accounts(None).expect("list after delete").is_empty());

        let after_out = build_list_output(&store).expect("list output after delete");
        assert!(after_out.accounts.is_empty());
        let after_plain = format_list_plain(&after_out, &Style { color: false }).join("\n");
        assert!(after_plain.contains("No plugin accounts added yet"));
    }

    #[test]
    fn rejects_secret_passed_as_field_argument() {
        let dir = TempDir::new("reject-secret-arg");
        let store = PluginStore::with_default_catalog(&dir.0, MemoryVault::new())
            .expect("create store");
        let entry = store.catalog().get("github").expect("github service");
        let cli_fields = parse_field_args(&["token=not-allowed".to_string()]).expect("parse");
        let mut input = Cursor::new(b"");
        let err = collect_fields_and_secrets(&entry.fields, &cli_fields, false, &mut input)
            .expect_err("secret via --field must be rejected");
        assert!(
            err.contains("never be passed on the command line"),
            "unexpected error: {err}"
        );
    }

    #[cfg(feature = "full")]
    #[test]
    fn enable_disable_harness_and_test_readiness_work() {
        struct FixedPrograms {
            has_node: bool,
        }
        impl ProgramLookup for FixedPrograms {
            fn exists(&self, program: &str) -> bool {
                self.has_node && matches!(program, "node" | "npx")
            }
        }

        let dir = TempDir::new("enable-disable-test");
        let store = PluginStore::with_default_catalog(&dir.0, MemoryVault::new())
            .expect("create store");
        let saved = store
            .save_account(
                "kubernetes",
                "Demo",
                &BTreeMap::new(),
                &BTreeMap::new(),
                None,
                &[],
            )
            .expect("save kubernetes account");

        assert_eq!(parse_harness_arg("freehand").unwrap(), Harness::Freehand);
        assert_eq!(parse_harness_arg("FreeHand").unwrap(), Harness::Freehand);
        assert!(parse_harness_arg("unknown-tool").is_err());

        let enabled = store
            .set_harness_enabled(&saved.name, Harness::Freehand, true)
            .expect("enable freehand");
        assert_eq!(enabled_harnesses_of(&enabled), vec!["freehand".to_string()]);

        let disabled = store
            .set_harness_enabled(&saved.name, Harness::Freehand, false)
            .expect("disable freehand");
        assert!(enabled_harnesses_of(&disabled).is_empty());

        let missing = store
            .test_account_ready(&saved.name, &FixedPrograms { has_node: false })
            .expect("test missing program");
        assert!(!missing.ready);
        let missing_text = format_readiness_plain(&missing, &Style { color: false }).join("\n");
        assert!(missing_text.contains("Not ready"));

        let ready = store
            .test_account_ready(&saved.name, &FixedPrograms { has_node: true })
            .expect("test ready");
        assert!(ready.ready);
        let ready_text = format_readiness_plain(&ready, &Style { color: false }).join("\n");
        assert!(ready_text.contains("Ready"));
    }
}

//! Lazy MCP plugin bridge for `eva chat` and `eva run`.
//!
//! Selected plugins are advertised to the model as one catalogue line each and are
//! only started when the model calls `load_plugin`. Started plugin processes are
//! always shut down on exit, Drop, or Ctrl-C.

mod own_page;
use eva_webtools::{project_files, served};

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use eva_approvals::Mode;
use eva_mcp::{McpClient, McpTool, McpToolDef};
use eva_plugins::access::{Answer, App, Caller, Rule, Who};
use eva_plugins::known::{in_words, AccessChange};
use eva_plugins::{AccountView, PluginStore, ServiceReach, Vault};
use serde_json::{json, Value};

use crate::plugins_cmd::{find_account_any, CliProgramLookup};

/// Harness tool name for lazily connecting a plugin and reading its tool definitions.
pub(crate) const LOAD_PLUGIN_TOOL: &str = "load_plugin";

/// Harness tool name for invoking one tool on a loaded plugin.
pub(crate) const CALL_PLUGIN_TOOL: &str = "call_plugin";

#[derive(Clone, Debug)]
struct SelectedPlugin {
    account: AccountView,
    summary: String,
}

impl SelectedPlugin {
    /// Keep the catalogue to one line per plugin, including for small local models.
    fn description(&self) -> &str {
        let account = &self.account;
        if account.service == "slack" {
            return if account.read_only {
                "Slack is read-only. For sending, show the user `eva plugins slack-posting ACCOUNT on` and ask them to reopen this chat. Never change permissions or retry sends automatically."
            } else {
                "Slack. Use search_recent for a partial search and read_file for documents when listed. Never look for credentials. For sends, check for conversations_add_message. If sending reports missing_scope, ask the user to add chat:write and reinstall the Slack app. Never retry a send automatically."
            };
        }
        if account.ready && account.enabled.includes("eva", None) && account.enabled.eva != Some(false) {
            if let Some(hint) = account.access.reader_hint(&account.service) {
                return hint;
            }
        }
        self.summary.trim()
    }
}

struct LoadedAccount {
    client: Arc<McpClient>,
    tools: BTreeMap<String, McpTool>,
    defs: BTreeMap<String, McpToolDef>,
}

/// Shared state for selected plugins during one `eva chat` or `eva run` command.
pub(crate) struct PluginBridge {
    data_dir: PathBuf,
    selected: Vec<SelectedPlugin>,
    custom: BTreeMap<String, eva_mcp::CustomMcpServer>,
    /// Tools of `--allow-tool` per `account_id`. They run without a question in this command.
    allowed: BTreeMap<String, BTreeSet<String>>,
    /// Started MCP clients keyed by `account_id`.
    loaded: Arc<Mutex<BTreeMap<String, Arc<LoadedAccount>>>>,
    only_reads: bool,
    browsing: Browsing,
}

/// What Eva remembers about her own browser during one command.
#[derive(Default)]
struct Browsing {
    /// The next call runs because of the page that it is about, and nobody said yes to it.
    by_page: AtomicBool,
    /// Where a step went that the person allowed. What stands there may be read.
    allowed: Mutex<BTreeSet<String>>,
    /// The pictures that this command took.
    pictures: Mutex<BTreeSet<PathBuf>>,
    files: project_files::ProjectFiles,
}

/// Eva's own browser as it is now.
struct Browser<'a>(&'a McpClient, &'a project_files::ProjectFiles);

impl Browser<'_> {
    fn ask(&self, tool: &str, arguments: Value) -> Option<String> {
        let answer = self.0.call_tool(tool, arguments, Some(Duration::from_secs(10)), None).ok()?;
        (!answer.is_error).then(|| eva_mcp::render_content_blocks(&answer.content))
    }

    fn inside(&self) -> Inside {
        let answer = self.0.call_tool("browser_run_code_unsafe", json!({ "code": COUNT_PAGES_INSIDE }), Some(Duration::from_secs(10)), None);
        answer.map_or(Inside::Another, |answer| inside_from(&eva_mcp::render_content_blocks(&answer.content)))
    }
}

impl own_page::Around for Browser<'_> {
    fn serves(&self, port: u16) -> bool {
        self.1.is_at(port) || served::by_this_run(port)
    }

    fn page(&self) -> Vec<String> {
        self.ask("browser_tabs", json!({ "action": "list" })).map_or_else(Vec::new, |tabs| own_page::in_front(&tabs))
    }

    fn has_frames(&self) -> bool {
        self.inside() == Inside::Another
    }
}

/// What the browser says about pages inside the page in front.
#[derive(PartialEq)]
enum Inside {
    Nothing,
    /// There is one, there was one since the last look, or nobody can tell.
    Another,
    /// A dialog is open. Until it is answered the browser does nothing else.
    Dialog,
}

/// Counts the pages inside the page in front, and those that came and went since the last look. The
/// browser itself knows them all, also where the text of the page names none. The answer comes as an
/// error, because the browser waits half a second after code that ends well.
///
/// From the first look on, a page inside that has another address opens no dialog, as in the Chrome
/// of a person. Whoever answers a dialog answers the page of this run.
const COUNT_PAGES_INSIDE: &str = "async (page) => { \
    const context = page.context(); \
    const watch = (page) => { if (page.evaCame !== undefined) return; page.evaCame = 0; page.on('framenavigated', (frame) => { if (frame.parentFrame()) page.evaCame += 1; }); }; \
    watch(page); \
    if (!context.evaWatches) { context.evaWatches = true; context.on('page', watch); \
        await context.addInitScript(() => { try { void window.top.document; } catch { window.alert = () => {}; window.confirm = () => false; window.prompt = () => null; } }); } \
    const count = page.evaCame + page.frames().length - 1; \
    page.evaCame = 0; \
    throw new Error('eva-pages-inside=' + count + ';'); }";

fn inside_from(answer: &str) -> Inside {
    // Only at the start: a page can write the same into a dialog.
    let count = answer.strip_prefix("### Error\nError: eva-pages-inside=").and_then(|rest| rest.split_once(';')).and_then(|(count, _)| count.parse::<usize>().ok());
    match count {
        Some(0) => Inside::Nothing,
        None if answer.starts_with("### Error\nError: Tool \"browser_run_code_unsafe\" does not handle the modal state.") => Inside::Dialog,
        _ => Inside::Another,
    }
}

/// Whether a call runs in this mode because of the page that it is about, not because all calls do.
fn asks_by_page(mode: Option<Mode>) -> bool {
    matches!(mode, Some(Mode::Smart | Mode::Changes | Mode::Edits))
}

/// One `call_plugin`, and what the person chose for it.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedPluginCall {
    pub(crate) account_id: String,
    pub(crate) account_name: String,
    pub(crate) plugin_label: String,
    pub(crate) tool_name: String,
    /// Eva's own isolated headless browser battery, never the person's signed-in Chrome.
    pub(crate) battery_browser: bool,
    /// `--allow-tool` names this tool.
    pub(crate) allowed_here: bool,
    pub(crate) answer: Answer,
}

impl ResolvedPluginCall {
    /// Whether this call only opens or reads a public page in Eva's browser battery, without
    /// clicking, typing, running code, reading cookies or writing files.
    pub(crate) fn opens_or_reads_public_page(&self, arguments: &Value) -> bool {
        self.opens_or_reads_public_page_with(arguments, &eva_webtools::SystemResolver)
    }

    fn opens_or_reads_public_page_with(&self, arguments: &Value, resolver: &dyn eva_webtools::HostResolver) -> bool {
        if !self.battery_browser || self.answer.tool.fresh() {
            return false;
        }
        let input = arguments.get("arguments").unwrap_or(&Value::Null);
        match self.tool_name.as_str() {
            "browser_navigate" => {
                let Some(url) = input.get("url").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    return false;
                };
                eva_webtools::validate_url(url, &[], resolver)
                    .is_ok_and(|validated| plain_public_page(validated.url.path(), validated.url.query()))
            }
            "browser_tabs" => input.get("action").and_then(Value::as_str) == Some("list"),
            "browser_snapshot"
            | "browser_console_messages"
            | "browser_network_requests"
            | "browser_network_request"
            | "browser_wait_for"
            | "browser_verify_text_visible"
            | "browser_verify_element_visible"
            | "browser_verify_list_visible"
            | "browser_verify_value" => !self.answer.tool.sorted.writes_file(input) && !writes_browser_file(input),
            _ => false,
        }
    }
}

/// Eva's own browser without sign-ins.
fn is_own_browser(account: &AccountView) -> bool {
    account.service == "playwright" && account.managed_browser
}

fn writes_browser_file(input: &Value) -> bool {
    const FILE_FIELDS: &[&str] = &[
        "filename", "filePath", "file_path", "path", "output_path", "output_file", "output_dir", "save_to", "save_as",
    ];
    FILE_FIELDS.iter().any(|field| {
        input.get(*field).is_some_and(|v| !matches!(v, Value::Null | Value::Bool(false)) && v.as_str() != Some(""))
    })
}

fn plain_public_page(path: &str, query: Option<&str>) -> bool {
    const RISKY_PATHS: &[&str] = &[
        "delete", "remove", "logout", "signout", "login", "signin", "signup", "register", "checkout", "pay", "payment",
        "payments", "buy", "purchase", "unsubscribe", "subscribe", "download", "confirm", "cancel", "upload", "transfer",
        "auth", "oauth", "password",
    ];
    const DOWNLOAD_EXTS: &[&str] = &[
        "zip", "dmg", "exe", "msi", "pkg", "deb", "rpm", "apk", "tar", "gz", "tgz", "7z", "rar", "iso", "pdf", "csv",
        "doc", "docx", "xls", "xlsx", "ppt", "pptx", "jar", "bin", "sh", "bat",
    ];
    let has_risky = |text: &str| {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .any(|w| RISKY_PATHS.contains(&w))
    };
    let ext = path.rsplit('/').next().and_then(|last| last.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    !ext.is_some_and(|e| DOWNLOAD_EXTS.contains(&e.as_str())) && !has_risky(path) && !has_risky(query.unwrap_or(""))
}

/// The plugins of a run that names none: every account that is ready, on and shared with Eva.
/// My Chrome stays out, because it needs a person in a chat.
fn usual<V: Vault>(store: &PluginStore<V>, runtime: &Path) -> Result<Vec<SelectedPlugin>, String> {
    let policy = EvaPluginPolicy::read(store.data_dir(), runtime)?;
    let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
    Ok(accounts.into_iter().filter_map(|account| {
        let entry = account.entry(store.catalog())?;
        let shared = account.ready
            && account.enabled.eva.unwrap_or(true)
            && account.enabled.includes("eva", None)
            && account.service != eva_plugins::my_chrome::SERVICE
            && !matches!(entry.reach(account.read_only), ServiceReach::NotAToolServer)
            && policy.allows(Some(&account.id))
            && (account.service != "firecrawl-local" || policy.web_enabled && account.access.offers_read(eva_plugins::firecrawl_local::READ));
        shared.then(|| SelectedPlugin { summary: entry.summary.clone(), account })
    }).collect())
}

/// Eva's own browser was there and its files are not whole any more, so the model is not offered it.
fn damaged_browser(data_dir: &Path) -> Option<String> {
    let damaged = eva_plugins::headless::setup(data_dir).damaged;
    damaged.then(|| "Eva works without her own browser now, because its files are damaged. This gets it again: eva batteries install browser".into())
}

/// The same limits apply when offering a plugin and when setting it up.
pub(crate) struct EvaPluginPolicy {
    pub(crate) web_enabled: bool,
    ids: Option<BTreeSet<String>>,
}

impl EvaPluginPolicy {
    pub(crate) fn read(data: &Path, runtime: &Path) -> Result<Self, String> {
        #[derive(serde::Deserialize)]
        struct Config {
            web: Option<Web>,
            agents: Option<BTreeMap<String, Agent>>,
        }
        #[derive(serde::Deserialize)]
        struct Web { enabled: Option<bool> }
        #[derive(serde::Deserialize)]
        struct Agent { plugins: Option<Vec<String>> }

        let mut policy = Self { web_enabled: true, ids: None };
        // A legacy plugin store can have its own restrictions in addition to the daemon's.
        for dir in [Some(runtime), (data != runtime).then_some(data)].into_iter().flatten() {
            let path = dir.join(crate::base::CONFIG_FILE_NAME);
            let raw = match std::fs::read_to_string(&path) {
                Ok(raw) => raw,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(format!("Eva could not read {} to check plugin access.", path.display())),
            };
            let config: Config = toml::from_str(&raw).map_err(|_| {
                format!("Check the web and plugin settings in {} before using plugins.", path.display())
            })?;
            policy.web_enabled &= config.web.and_then(|w| w.enabled).unwrap_or(true);
            if let Some(ids) = config.agents.and_then(|mut a| a.remove("eva")).and_then(|a| a.plugins) {
                let mut ids: BTreeSet<_> = ids.iter().map(|id| id.trim().to_ascii_lowercase()).collect();
                if !ids.contains("all") {
                    if let Some(old) = &policy.ids {
                        ids.retain(|id| old.contains(id));
                    }
                    policy.ids = Some(ids);
                }
            }
        }
        Ok(policy)
    }

    /// A new account has no ID yet and needs an unrestricted list.
    pub(crate) fn allows(&self, id: Option<&str>) -> bool {
        self.ids.as_ref().is_none_or(|ids| id.is_some_and(|id| ids.contains(id)))
    }
}

impl PluginBridge {
    /// The plugins for one command: the named ones, or else the usual ones. When Eva cannot read
    /// its plugins and nobody asked for one, the command goes on without them and says so.
    pub(crate) fn for_command(args: &crate::harness_cmd::HarnessCommonArgs) -> Result<(Option<Arc<Self>>, Option<String>), String> {
        let dir = crate::eva_data_dir();
        if args.no_plugins {
            return Ok((None, None));
        }
        let runtime = crate::base::resolve_eva_home();
        if args.all_plugins || !args.plugins.is_empty() || !args.allow_tools.is_empty() {
            return Self::from_cli(dir, &runtime, args).map(|bridge| (bridge, None));
        }
        if !dir.join(eva_plugins::STORE_FILE).exists() && !dir.join(eva_mcp::CUSTOM_SERVERS_FILE).exists() {
            return Ok((None, None));
        }
        Ok(match Self::from_cli(dir.clone(), &runtime, args) {
            Ok(bridge) => (bridge, damaged_browser(&dir)),
            Err(why) => (None, Some(format!("Eva goes on without your plugins. {why}"))),
        })
    }

    /// Build a bridge for `--plugin <account>` / `--plugins` and `--allow-tool <account>:<tool>`.
    pub(crate) fn from_cli(
        data_dir: PathBuf,
        runtime: &Path,
        args: &crate::harness_cmd::HarnessCommonArgs,
    ) -> Result<Option<Arc<Self>>, String> {
        let store = PluginStore::open_default(&data_dir).map_err(|e| e.to_string())?;
        let mut selected = Vec::new();
        if !args.all_plugins && args.plugins.is_empty() {
            selected = usual(&store, runtime)?;
            if args.no_web {
                selected.retain(|p| p.account.service != "firecrawl-local");
            }
        }
        let mut seen_ids: BTreeSet<String> = selected.iter().map(|p| p.account.id.clone()).collect();

        if args.all_plugins {
            let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
            for acc in accounts {
                let Some(entry) = acc.entry(store.catalog()) else {
                    continue;
                };
                if matches!(entry.reach(acc.read_only), ServiceReach::NotAToolServer) {
                    continue;
                }
                if seen_ids.insert(acc.id.clone()) {
                    selected.push(SelectedPlugin {
                        summary: entry.summary.clone(),
                        account: acc,
                    });
                }
            }
        }

        let mut custom = BTreeMap::new();
        if data_dir.join(eva_mcp::CUSTOM_SERVERS_FILE).exists() {
            let policy = EvaPluginPolicy::read(&data_dir,runtime)?;
            let servers = eva_mcp::CustomMcpStore::new(&data_dir).list().map_err(|e|e.to_string())?;
            for srv in servers {
                let key = format!("custom:{}",srv.id);
                if !srv.enabled || (!srv.approved_command && matches!(srv.transport,eva_mcp::CustomMcpTransport::Stdio{..}))
                    || !(policy.allows(Some(&key)) || policy.allows(Some(&srv.id))) {continue}
                if !args.plugins.is_empty() && !args.all_plugins && !args.plugins.iter().any(|id|id==&key){continue}
                let mut app = App::custom(&srv.name);
                app.account.name = key.clone();
                app.account.id = key.clone();
                app.account.ready = true;
                app.account.service_label = "Custom MCP".into();
                selected.push(SelectedPlugin{account:app.account, summary:"Connected MCP server. Load its current tools before calling.".into()});
                custom.insert(key,srv);
            }
        }
        for raw in &args.plugins {
            if custom.contains_key(raw){continue}
            let acc = find_account_any(&store, raw)?;
            let Some(entry) = acc.entry(store.catalog()) else {
                return Err(format!(
                    "Plugin '{}' refers to unknown service '{}'.",
                    acc.name, acc.service
                ));
            };
            if matches!(entry.reach(acc.read_only), ServiceReach::NotAToolServer) {
                return Err(format!(
                    "{} is not a tool server and cannot be used as a plugin.",
                    entry.label
                ));
            }
            if seen_ids.insert(acc.id.clone()) {
                selected.push(SelectedPlugin {
                    summary: entry.summary.clone(),
                    account: acc,
                });
            }
        }

        let mut allowed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for raw in &args.allow_tools {
            let (account_ref, tool_name) = parse_allow_tool_arg(raw)?;
            let id = if custom.contains_key(&account_ref) {
                account_ref
            } else {
                find_account_any(&store, &account_ref)?.id
            };
            allowed.entry(id).or_default().insert(tool_name);
        }

        if selected.is_empty() && !args.all_plugins {
            return Ok(None);
        }
        Ok(Some(Arc::new(Self {
            custom,
            data_dir,
            selected,
            allowed,
            loaded: Arc::default(),
            only_reads: false,
            browsing: Browsing::default(),
        })))
    }

    /// How many connected plugins there are, matching `/plugins` (without Eva's own browser).
    pub(crate) fn count(&self) -> usize {
        self.selected
            .iter()
            .filter(|item| item.account.ready && item.account.service != crate::batteries::BROWSER_DRIVER)
            .count()
    }

    /// Format the model-facing system prompt section: one catalogue line per selected plugin.
    pub(crate) fn catalogue_prompt_section(&self) -> Option<String> {
        if self.selected.is_empty() {
            return None;
        }
        let mut lines = Vec::with_capacity(self.selected.len() + 2);
        lines.push(
            "Call `load_plugin` with the plugin name to see its tools, then `call_plugin` to run one."
                .to_string(),
        );
        for item in &self.selected {
            let summary = item.description();
            if summary.is_empty() {
                lines.push(format!(
                    "- {} ({})",
                    item.account.name, item.account.service_label
                ));
            } else {
                lines.push(format!(
                    "- {} ({}): {}",
                    item.account.name, item.account.service_label, summary
                ));
            }
        }
        Some(lines.join("\n"))
    }

    /// A folder helper shares live connections with its parent. It has no browser
    /// session or page grants and cannot dispatch writes even under full access.
    pub(crate) fn for_helpers(&self) -> Option<Arc<Self>> {
        let selected: Vec<_> = self.selected.iter()
            .filter(|p| !is_own_browser(&p.account) && p.account.service != "my-chrome")
            .cloned().collect();
        if selected.is_empty() { return None; }
        Some(Arc::new(Self {
            data_dir: self.data_dir.clone(),
            selected,
            custom: self.custom.clone(),
            allowed: self.allowed.clone(),
            loaded: Arc::clone(&self.loaded),
            only_reads: true,
            browsing: Browsing::default(),
        }))
    }

    /// Build the two harness tools (`load_plugin` and `call_plugin`) backed by this bridge.
    pub(crate) fn harness_tools(self: &Arc<Self>) -> Vec<Box<dyn Tool>> {
        vec![
            Box::new(LoadPluginTool {
                description: if self.only_reads {
                    let names = self.selected.iter().map(|p| p.account.name.as_str()).collect::<Vec<_>>().join(", ");
                    format!("Load read tools from a connected app. Use call_plugin to run one. Available apps: {names}")
                } else {
                    "Start a listed plugin on demand and return the tools it provides.".into()
                },
                bridge: Arc::clone(self),
            }),
            Box::new(CallPluginTool {
                bridge: Arc::clone(self),
            }),
        ]
    }

    fn find_selected(&self, query: &str) -> Result<&SelectedPlugin, String> {
        let needle = query.trim();
        if needle.is_empty() {
            return Err("Plugin name cannot be empty.".to_string());
        }
        if let Some(exact) = self
            .selected
            .iter()
            .find(|p| p.account.id == needle || p.account.name.eq_ignore_ascii_case(needle))
        {
            return Ok(exact);
        }
        let matches: Vec<&SelectedPlugin> = self
            .selected
            .iter()
            .filter(|p| {
                p.account.label.eq_ignore_ascii_case(needle)
                    || p.account.service.eq_ignore_ascii_case(needle)
                    || p.account.service_label.eq_ignore_ascii_case(needle)
            })
            .collect();
        match matches.len() {
            0 => Err(format!("Plugin '{needle}' is not enabled for this run.")),
            1 => Ok(matches[0]),
            _ => {
                let names: Vec<&str> = matches.iter().map(|p| p.account.name.as_str()).collect();
                Err(format!(
                    "More than one enabled plugin matches '{needle}': {}.",
                    names.join(", ")
                ))
            }
        }
    }

    /// The account as the person has set it at this moment.
    fn app(&self, account: &AccountView) -> Result<App, String> {
        if let Some(server)=self.custom.get(&account.id) {
            let current=eva_mcp::CustomMcpStore::new(&self.data_dir).list().map_err(|e|e.to_string())?;
            if !current.contains(server) || !server.enabled { return Err("The MCP connection changed. Reopen this chat to review it.".into()); }
            let mut app=App::custom(&server.name);
            app.account=account.clone();
            return Ok(app);
        }
        let app = PluginStore::open_default(&self.data_dir).and_then(|store| store.app(&account.id)).map_err(|e| e.to_string())?;
        if app.account.id != account.id || app.account.service != account.service || app.account.native_revision != account.native_revision {
            return Err("The connection changed. Reopen this chat to review it.".into());
        }
        Ok(app)
    }

    /// Look up a `call_plugin` and what the person chose for it. `None` when it names no plugin of
    /// this command, so that running it says what is wrong.
    pub(crate) fn resolve_call(&self, args: &Value, folder: &Path) -> Option<Result<ResolvedPluginCall, String>> {
        let plugin_query = args.get("plugin").and_then(Value::as_str)?;
        let tool_name = args.get("tool").and_then(Value::as_str)?;
        let account = &self.find_selected(plugin_query).ok()?.account;
        let app = match self.app(account) {
            Ok(app) => app,
            Err(why) => return Some(Err(why)),
        };
        let def = self.loaded.lock().ok().and_then(|map| map.get(&account.id)?.defs.get(tool_name).cloned());
        let mut input = args.get("arguments").cloned().unwrap_or_else(||json!({}));
        if let Some(def) = &def {
            let loaded = self.loaded.lock().ok()?;
            let client = &loaded.get(&account.id)?.client;
            input = match client.prepare_native(def, input) {
                Ok(value) => value,
                Err(why) => return Some(Err(why)),
            };
        }
        let input = &input;
        if self.only_reads && !def.as_ref().is_some_and(|d| helper_read(&app, d, input, folder)) {
            return Some(Err("Load the app first. Helpers can only read from apps.".into()));
        }
        // "Allow everything" is looked at where the person can also be asked.
        let caller = Caller { who: Who::Terminal { mode: Mode::Strict }, only_reads: self.only_reads };
        let answer = match &def {
            Some(def) => app.decide(def, input, folder, &caller),
            None => app.decide_named(tool_name, input, folder, &caller),
        };
        Some(Ok(ResolvedPluginCall {
            account_id: account.id.clone(),
            account_name: account.name.clone(),
            plugin_label: account.service_label.clone(),
            tool_name: tool_name.to_string(),
            battery_browser: is_own_browser(account),
            allowed_here: self.allowed.get(&account.id).is_some_and(|tools| tools.contains(tool_name)),
            answer,
        }))
    }

    /// Keep "Always allow this tool" with the account.
    pub(crate) fn allow_tool_always(&self, account_id: &str, tool_name: &str) -> Result<(), String> {
        let change = AccessChange { tools: BTreeMap::from([(tool_name.to_string(), Some(Rule::Allow))]), ..AccessChange::default() };
        PluginStore::open_default(&self.data_dir)
            .and_then(|store| store.change_access(account_id, &change))
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Connect to a selected plugin on demand (or reuse the existing connection) and return
    /// its tools, without those that are off.
    fn ensure_loaded(&self, plugin_query: &str) -> Result<(&SelectedPlugin, BTreeMap<String, McpToolDef>), String> {
        let selected = self.find_selected(plugin_query)?;
        let account_id = selected.account.id.clone();

        // Serialize first discovery so concurrent helpers cannot start two copies
        // or replace the connection between a policy decision and dispatch.
        let mut guard = self.loaded.lock().map_err(|_| "Plugin state lock poisoned.".to_string())?;
        if let Some(existing) = guard.get(&account_id) {
            let app = self.app(&selected.account)?;
            return Ok((selected, shown(&app, &existing.defs, self.only_reads)));
        }

        let store = PluginStore::open_default(&self.data_dir).map_err(|e| e.to_string())?;
        let custom = self.custom.get(&account_id);
        let config = if let Some(server)=custom {
            self.app(&selected.account)?;
            crate::mcp_cmd::custom_server_to_plugin_config(server)?
        } else {
            store.mcp_config(&account_id, &CliProgramLookup).map_err(|e|e.to_string())?
        };

        let client = Arc::new(McpClient::connect_native(&config, selected.account.service == "slack").map_err(|err| {
            format!(
                "Could not start plugin '{}' ({}): {}",
                selected.account.name, selected.account.service_label, err.about(&selected.account.service_label)
            )
        })?);

        let defs_vec = match client.native_tools() {
            Ok(d) => d,
            Err(err) => {
                let _ = client.shutdown();
                return Err(format!(
                    "Could not list tools for plugin '{}' ({}): {}",
                    selected.account.name, selected.account.service_label, err.about(&selected.account.service_label)
                ));
            }
        };

        let app = if custom.is_some() {
            self.app(&selected.account)?
        } else {
            store.saw_tools(&account_id, &defs_vec).map_err(|e| {
                let _ = client.shutdown();
                e.to_string()
            })?
        };
        let mut tools = BTreeMap::new();
        let mut defs = BTreeMap::new();
        for def in defs_vec {
            let name = def.name.clone();
            if let Ok(tool) = McpTool::from_def(Arc::clone(&client), def.clone(), &config) {
                tools.insert(name.clone(), tool);
                defs.insert(name, def);
            }
        }

        let offered = shown(&app, &defs, self.only_reads);
        guard.insert(account_id, Arc::new(LoadedAccount { client, tools, defs }));
        Ok((selected, offered))
    }

    /// Whether this call tries a page of this run in Eva's own browser. That counts like a check in
    /// the project, so it runs where such a check runs without a question.
    pub(crate) fn tries_own_page(&self, call: &ResolvedPluginCall, args: &Value, folder: &Path, mode: Mode) -> bool {
        let runs_checks = matches!(mode, Mode::Smart | Mode::Everything(_) | Mode::Full);
        if !runs_checks || !call.battery_browser || call.answer.tool.fresh() {
            return false;
        }
        let Some(client) = self.loaded.lock().ok().and_then(|loaded| Some(Arc::clone(&loaded.get(&call.account_id)?.client))) else { return false };
        let input = args.get("arguments").unwrap_or(&Value::Null);
        let mut pictures = self.browsing.pictures.lock().unwrap_or_else(|e| e.into_inner());
        let tried = own_page::is_tried(&call.tool_name, input, folder, &pictures, &Browser(&client, &self.browsing.files));
        if let Some(name) = input.get("filename").filter(|_| tried) {
            let picture = own_page::picture(name, folder, &pictures);
            pictures.extend(picture);
        }
        tried
    }

    /// Whether this call only opens or reads a public page, or reads the one that is open. A page of
    /// this run can hold one of somebody else, and to read that asks, unless everything runs.
    pub(crate) fn opens_or_reads_freely(&self, call: &ResolvedPluginCall, args: &Value, mode: Mode) -> bool {
        if !call.opens_or_reads_public_page(args) {
            return false;
        }
        let Some(client) = self.loaded.lock().ok().and_then(|loaded| Some(Arc::clone(&loaded.get(&call.account_id)?.client))) else { return true };
        let allowed = self.browsing.allowed.lock().unwrap_or_else(|e| e.into_inner());
        !asks_by_page(Some(mode)) || !own_page::reads_another(&call.tool_name, &allowed, &Browser(&client, &self.browsing.files))
    }

    /// What helps when a page of this computer was not opened, where a page of this run would be.
    pub(crate) fn served_by_others(&self, call: &ResolvedPluginCall, args: &Value, mode: Mode) -> &'static str {
        let known = cfg!(any(target_os = "linux", target_os = "macos")) && call.battery_browser && matches!(mode, Mode::Smart | Mode::Everything(_) | Mode::Full);
        match args.pointer("/arguments/isolatedContext") {
            Some(name) if known && !name.is_null() => ". Open an empty tab there first, then go to your page with browser_navigate",
            _ if known => own_page::help(args.pointer("/arguments/url")),
            _ => "",
        }
    }

    /// The next call runs only because of the page that it is about. A page can lead elsewhere, so
    /// Eva looks where it ended before she shows what stands there. Where everything runs, it may
    /// lead anywhere. `None` for a call that somebody has to allow.
    pub(crate) fn goes_by_page(&self, mode: Option<Mode>) {
        self.browsing.by_page.store(asks_by_page(mode), Ordering::SeqCst);
    }

    /// After a step in Eva's own browser: what stands on a page that nobody allowed is not shown. Then
    /// the answer says why.
    fn stays_where_it_may(&self, client: &McpClient, tool: &str, by_page: bool, output: ToolOutput) -> Result<ToolOutput, ToolOutput> {
        let browser = Browser(client, &self.browsing.files);
        let page = own_page::Around::page(&browser);
        let mut allowed = self.browsing.allowed.lock().unwrap_or_else(|e| e.into_inner());
        if !by_page {
            allowed.extend(page.iter().filter_map(|url| own_page::place(url)));
            return Ok(output);
        }
        if own_page::may_be_shown(&page, &allowed, &browser) {
            // Also after a step that shows nothing, or its pages would count for the next one.
            let inside = browser.inside();
            // It came only after Eva had looked, so it is not shown. The next look asks.
            if own_page::shows(tool) && !output.is_error && own_page::is_only_tried(&page, &allowed, &browser) {
                match inside {
                    Inside::Nothing => {}
                    Inside::Another => return Err(ToolOutput::err("This page holds another page inside now, and Eva cannot tell whose. Read it again: then the person is asked.")),
                    Inside::Dialog => return Err(ToolOutput::err("The page opened a dialog meanwhile. Answer it with browser_handle_dialog, then read the page again.")),
                }
            }
            return Ok(output);
        }
        let _ = browser.ask("browser_navigate", json!({ "url": "about:blank" }));
        Err(ToolOutput::err(match &page[..] {
            [url] => format!(
                "The page led to {}, which this run does not serve and which is not public. Eva left it and shows nothing of it. If you need that page, open it with browser_navigate: then the person is asked.",
                own_page::plain(url)
            ),
            // Two readings: the title of the page looks like an address.
            _ => "Eva could not tell which page is open now, so she closed it. Open the page again.".to_string(),
        }))
    }

    fn execute_tool(
        &self,
        plugin_query: &str,
        tool_name: &str,
        mut tool_args: Value,
        ctx: &ToolContext<'_>,
    ) -> ToolOutput {
        let selected = match self.find_selected(plugin_query) {
            Ok(s) => s,
            Err(msg) => return ToolOutput::err(msg),
        };
        let plugin_label = selected.account.service_label.clone();

        let guard = match self.loaded.lock() {
            Ok(g) => g,
            Err(_) => return ToolOutput::err("Plugin state lock poisoned."),
        };
        let Some(loaded) = guard.get(&selected.account.id).cloned() else {
            return ToolOutput::err(format!(
                "Plugin '{}' is not loaded yet. Call `load_plugin` first.",
                selected.account.name
            ));
        };
        drop(guard);
        let Some(tool) = loaded.tools.get(tool_name) else {
            return ToolOutput::err(format!(
                "Plugin '{}' does not have a tool named '{tool_name}'.",
                selected.account.name
            ));
        };
        // A connection or tool may have been switched off while the question stood.
        let app = match self.app(&selected.account) {
            Ok(app) => app,
            Err(reason) => return ToolOutput::err(reason),
        };
        if app.account.enabled.paused || !loaded.defs.get(tool_name).is_some_and(|def| app.shows(def)) {
            return ToolOutput::err("This tool is off. Review the connection in Plugins.");
        }
        if let Some(def) = loaded.defs.get(tool_name) {
            tool_args = match loaded.client.prepare_native(def, tool_args) {
                Ok(args) => args,
                Err(why) => return ToolOutput::err(why),
            };
        }
        if self.only_reads && !helper_read(&app, &loaded.defs[tool_name], &tool_args, ctx.workspace.root()) {
            return ToolOutput::err("Helpers can only read from apps. Leave changes and sends to the main agent.");
        }
        let title = loaded.defs.get(tool_name).and_then(|d| d.title.as_deref()).map(str::trim).filter(|s| !s.is_empty());
        let tool_title = title.map_or_else(|| in_words(tool_name), str::to_string);

        let by_page = self.browsing.by_page.swap(false, Ordering::SeqCst);
        // To look at the page would open the browser again.
        let closes = tool_name == "browser_close" || tool_args.get("action").and_then(Value::as_str) == Some("close");
        // The browser itself opens no file.
        let own = is_own_browser(&selected.account);
        let file = tool_args.get("url").and_then(Value::as_str).filter(|_| own).and_then(|url| self.browsing.files.address(url, ctx.workspace.root()));
        let is_file = file.is_some();
        if let Some(address) = file {
            tool_args["url"] = address.into();
        }
        if own && (tool_name == "browser_navigate" || tool_name == "browser_tabs") && !closes {
            // The look must be there before the page is, or the page could open a dialog for another one.
            let _ = Browser(&loaded.client, &self.browsing.files).inside();
        }
        let picture = tool_args.get("filename").filter(|_| own && by_page && tool_name == "browser_take_screenshot").cloned();
        let mut output = tool.run(tool_args, ctx);
        if own && !closes {
            output = self.stays_where_it_may(&loaded.client, tool_name, by_page, output).unwrap_or_else(|why| {
                let pictures = self.browsing.pictures.lock().unwrap_or_else(|e| e.into_inner());
                // Eva just took it, and it may show what nobody allowed.
                let _ = picture.and_then(|name| own_page::picture(&name, ctx.workspace.root(), &pictures)).map(std::fs::remove_file);
                why
            });
        }
        if is_file && !output.is_error {
            output.content = format!("{}\n{}", output.content.trim_end(), project_files::NOTE);
        }
        output.summary = format!("{plugin_label}: {tool_title}");
        output
    }

    /// Cleanly shut down every started plugin process or HTTP session.
    pub(crate) fn shutdown_all(&self) {
        if let Ok(mut guard) = self.loaded.lock() {
            let drained: Vec<Arc<LoadedAccount>> = std::mem::take(&mut *guard).into_values().collect();
            for acc in drained {
                let _ = acc.client.shutdown();
            }
        }
    }
}

impl Drop for PluginBridge {
    fn drop(&mut self) {
        if !self.only_reads {
            self.shutdown_all();
        }
    }
}

fn helper_read(app: &App, def: &McpToolDef, args: &Value, project: &Path) -> bool {
    let caller = Caller { who: Who::Terminal { mode: Mode::Strict }, only_reads: true };
    let answer = app.decide(def, args, project, &caller);
    answer.says != eva_plugins::access::Says::Off
        && !answer.tool.sorted.unsure
        && !def.annotations.as_ref().is_some_and(|h| h.destructive_hint == Some(true))
}

fn shown(app: &App, defs: &BTreeMap<String, McpToolDef>, only_reads: bool) -> BTreeMap<String, McpToolDef> {
    defs.iter().filter(|(_, def)| app.shows(def)
        && (!only_reads || helper_read(app, def, &json!({}), Path::new("")))).map(|(name, def)| (name.clone(), def.clone())).collect()
}

/// What the model reads about the tools of a plugin, or about the one named `only`. When that takes
/// more than `limit` bytes, every tool gets one line, and the model asks for the one it needs.
fn describe_tools(
    plugin: &str,
    defs: &BTreeMap<String, McpToolDef>,
    only: Option<&str>,
    limit: usize,
) -> Result<String, String> {
    let shown: Vec<&McpToolDef> = defs.values().filter(|def| only.is_none_or(|name| def.name == name)).collect();
    if let (Some(name), true) = (only, shown.is_empty()) {
        return Err(format!(
            "Plugin '{plugin}' does not have a tool named '{name}'. Call `{LOAD_PLUGIN_TOOL}` without \"tool\" to see its tools."
        ));
    }
    let tools: Vec<Value> = shown
        .iter()
        .map(|d| {
            json!({
                "name": d.name,
                "title": d.title,
                "description": d.description,
                "input_schema": d.input_schema,
            })
        })
        .collect();
    let all = json!({ "plugin": plugin, "tools": tools });
    let whole = [serde_json::to_string_pretty(&all).unwrap_or_default(), all.to_string()];
    Ok(whole
        .into_iter()
        .find(|text| limit == 0 || text.len() <= limit)
        .unwrap_or_else(|| eva_mcp::short_tool_list(plugin, &shown, limit, ASK_FOR_ONE_TOOL).to_string()))
}

const ASK_FOR_ONE_TOOL: &str = "This plugin has too many tools to show all about them. Before you call one, call `load_plugin` again with its name in \"tool\" to see its arguments.";

pub(crate) fn parse_allow_tool_arg(raw: &str) -> Result<(String, String), String> {
    let parts = if let Some(id) = raw.strip_prefix("custom:") {
        id.split_once(':').map(|(key, tool)| (&raw[..7 + key.len()], tool))
    } else {
        raw.split_once(':')
    };
    let Some((account, tool)) = parts else {
        return Err(format!(
            "Invalid --allow-tool value '{raw}'. Use <account>:<tool>."
        ));
    };
    let account = account.trim();
    let tool = tool.trim();
    if account.is_empty() || tool.is_empty() {
        return Err(format!(
            "Invalid --allow-tool value '{raw}'. Use <account>:<tool>."
        ));
    }
    Ok((account.to_string(), tool.to_string()))
}

struct LoadPluginTool {
    description: String,
    bridge: Arc<PluginBridge>,
}

impl Tool for LoadPluginTool {
    fn name(&self) -> &str {
        LOAD_PLUGIN_TOOL
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "plugin": {
                    "type": "string",
                    "description": "Plugin account name from the available plugins list."
                },
                "tool": {
                    "type": "string",
                    "description": "Name of one tool, to see only that one with all its arguments."
                }
            },
            "required": ["plugin"]
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let label = args
            .get("plugin")
            .and_then(Value::as_str)
            .and_then(|q| self.bridge.find_selected(q).ok())
            .map(|s| s.account.service_label.as_str())
            .unwrap_or("plugin");
        format!("{label}: Load tools")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let Some(plugin) = args.get("plugin").and_then(Value::as_str) else {
            return ToolOutput::err("Missing required string argument 'plugin'.");
        };
        let only = args.get("tool").and_then(Value::as_str).map(str::trim).filter(|name| !name.is_empty());
        let described = self.bridge.ensure_loaded(plugin).and_then(|(selected, defs)| {
            let text = describe_tools(&selected.account.name, &defs, only, ctx.output_limit)?;
            Ok(ToolOutput::ok(text, format!("{}: Load tools", selected.account.service_label)))
        });
        described.unwrap_or_else(ToolOutput::err)
    }
}

struct CallPluginTool {
    bridge: Arc<PluginBridge>,
}

impl Tool for CallPluginTool {
    fn name(&self) -> &str {
        CALL_PLUGIN_TOOL
    }

    fn description(&self) -> &str {
        "Run a tool from a plugin that has been loaded with load_plugin."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "plugin": {
                    "type": "string",
                    "description": "Plugin account name."
                },
                "tool": {
                    "type": "string",
                    "description": "Tool name returned by load_plugin."
                },
                "arguments": {
                    "type": "object",
                    "description": "JSON arguments for the plugin tool."
                }
            },
            "required": ["plugin", "tool"]
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn summarize(&self, args: &Value) -> String {
        if let Some(Ok(call)) = self.bridge.resolve_call(args, Path::new("")) {
            return format!("{}: {}", call.plugin_label, call.answer.tool.title());
        }
        let tool = args
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("tool");
        format!("Plugin: {tool}")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let Some(plugin) = args.get("plugin").and_then(Value::as_str) else {
            return ToolOutput::err("Missing required string argument 'plugin'.");
        };
        let Some(tool) = args.get("tool").and_then(Value::as_str) else {
            return ToolOutput::err("Missing required string argument 'tool'.");
        };
        let tool_args = args
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.bridge.execute_tool(plugin, tool, tool_args, ctx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asking_off::LocalAsking;

    fn defs(count: usize, words: &str) -> BTreeMap<String, McpToolDef> {
        (0..count)
            .map(|n| {
                let name = format!("tool_{n:02}");
                let schema = json!({ "type": "object", "properties": { "id": { "type": "string", "description": words } } });
                let def = json!({ "name": name, "title": "Look", "description": "Look at one.", "inputSchema": schema });
                (name, serde_json::from_value(def).unwrap())
            })
            .collect()
    }

    #[test]
    fn a_page_inside_counts_also_when_nobody_can_tell() {
        let says = |answer: &str| inside_from(answer);
        assert!(says("### Error\nError: eva-pages-inside=0;") == Inside::Nothing);
        assert!(says("### Error\nError: Tool \"browser_run_code_unsafe\" does not handle the modal state.\n### Modal state\n- [\"alert\" dialog with message \"eva-pages-inside=0;\"]") == Inside::Dialog);
        for other in ["### Error\nError: eva-pages-inside=2;", "### Error\nError: eva-pages-inside=;", "eva-pages-inside=0;", "### Error\nError: Target closed\neva-pages-inside=0;", ""] {
            assert!(says(other) == Inside::Another, "{other}");
        }
    }

    #[test]
    fn a_plugin_that_fits_is_described_whole_and_a_long_one_by_its_names() {
        let small = defs(2, "Which one.");
        let whole = describe_tools("demo", &small, None, 16 * 1024).unwrap();
        let one = |def: &McpToolDef| json!({ "name": def.name, "title": "Look", "description": "Look at one.", "input_schema": def.input_schema });
        let all: Vec<Value> = small.values().map(one).collect();
        assert_eq!(whole, serde_json::to_string_pretty(&json!({ "plugin": "demo", "tools": all })).unwrap());
        assert_eq!(describe_tools("demo", &small, None, whole.len() - 1).unwrap(), json!({ "plugin": "demo", "tools": all }).to_string());

        let big = defs(60, &"words ".repeat(100));
        let list = describe_tools("demo", &big, None, 16 * 1024).unwrap();
        assert!(list.len() <= 16 * 1024 && list.contains(r#""tool_count":60"#) && list.contains(r#""tool_59(id?: string): Look at one.""#), "{list}");
        assert!(list.contains("a call with all its arguments"), "{list}");
        let tight = describe_tools("demo", &big, None, 1_200).unwrap();
        assert!(tight.len() <= 1_200 && tight.contains("call `load_plugin` again") && tight.contains(r#""tool_59"#), "{tight}");
        let asked: Value = serde_json::from_str(&describe_tools("demo", &big, Some("tool_07"), 16 * 1024).unwrap()).unwrap();
        assert_eq!(asked["tools"], json!([one(&big["tool_07"])]));
        let wrong = describe_tools("demo", &big, Some("tool_7"), 16 * 1024).unwrap_err();
        assert!(wrong.contains("'tool_7'") && wrong.contains("without \"tool\""), "{wrong}");
    }

    use crate::harness_cmd::{build_approval_gate, ApprovalMode, HarnessCommonArgs};
    use eva_harness::{ApprovalOutcome, ApprovalRequest};
    use eva_plugins::{MemoryVault, OnlyFor};

    /// Two accounts, saved in `dir`: one for everyone, and one per given change.
    fn saved(dir: &Path, change: impl Fn(&PluginStore<MemoryVault>, &str)) -> (PluginStore<MemoryVault>, String) {
        let store = PluginStore::with_default_catalog(dir, MemoryVault::new()).unwrap();
        let id = store.save_unassigned_account("free-search", "Pages", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
        store.set_account_engines(&id, true, &BTreeSet::new()).unwrap();
        change(&store, &id);
        (store, id)
    }

    #[test]
    fn a_run_gets_the_plugins_that_eva_may_use_and_no_other() {
        let count = |change: fn(&PluginStore<MemoryVault>, &str), settings: &str| {
            let home = tempfile::tempdir().unwrap();
            let (store, id) = saved(home.path(), change);
            std::fs::write(home.path().join("eva.toml"), settings.replace("ID", &id)).unwrap();
            usual(&store, home.path()).unwrap().len()
        };
        assert_eq!(count(|_, _| (), ""), 1);
        assert_eq!(count(|s, id| s.set_paused(id, true).unwrap(), ""), 0, "switched off");
        assert_eq!(count(|s, id| s.set_account_engines(id, false, &BTreeSet::new()).unwrap(), ""), 0, "not shared with Eva");
        assert_eq!(count(|s, id| s.set_only_for(id, Some(OnlyFor::Agents(vec!["demo".into()]))).unwrap(), ""), 0, "another agent");
        assert_eq!(count(|s, id| s.set_only_for(id, Some(OnlyFor::Chat { agent: "eva".into(), thread: "t".into() })).unwrap(), ""), 0, "one chat");
        assert_eq!(count(|s, id| s.set_only_for(id, Some(OnlyFor::Agents(vec!["eva".into()]))).unwrap(), ""), 1);
        assert_eq!(count(|_, _| (), "[agents.eva]\nplugins = []"), 0, "the settings file limits Eva");
        assert_eq!(count(|_, _| (), "[agents.eva]\nplugins = [\"ID\"]"), 1);
        assert_eq!(count(|_, _| (), "[agents.eva]\nplugins = [\"all\"]"), 1);

        let home = tempfile::tempdir().unwrap();
        let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
        let chrome = store.save_unassigned_account("my-chrome", "Mine", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
        let _ = store.set_account_engines(&chrome, true, &BTreeSet::new());
        assert!(usual(&store, home.path()).unwrap().is_empty(), "My Chrome needs a person in a chat");
    }

    #[test]
    fn helpers_only_see_reads_and_share_the_parent_connection_pool() {
        let home = tempfile::tempdir().unwrap();
        let (store, id) = saved(home.path(), |_, _| ());
        let parent = PluginBridge {
            data_dir: home.path().into(),
            selected: usual(&store, home.path()).unwrap(),
            custom: BTreeMap::new(),
            allowed: BTreeMap::new(),
            loaded: Arc::default(),
            browsing: Browsing::default(),
            only_reads: false,
        };
        let helper = parent.for_helpers().unwrap();
        assert!(Arc::ptr_eq(&parent.loaded, &helper.loaded));
        let app = store.app(&id).unwrap();
        let defs = ["get_item", "send_message", "delete_item", "get_dangerous"].map(|name| {
            let def: McpToolDef = serde_json::from_value(json!({"name":name,
                "annotations":{"readOnlyHint":true,"destructiveHint":name=="get_dangerous"},
                "inputSchema":{"type":"object","properties":{}}})).unwrap();
            (name.to_owned(), def)
        }).into_iter().collect();
        let offered = shown(&app, &defs, helper.only_reads);
        assert_eq!(offered.keys().cloned().collect::<Vec<_>>(), ["get_item"]);
        assert!(helper.harness_tools()[0].description().contains(&app.account.name));
    }

    #[test]
    fn cli_checks_custom_mcp_approval_scope_and_revocation() {
        #[derive(clap::Parser)]
        struct Typed {
            #[command(flatten)]
            args: HarnessCommonArgs,
        }
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        let db = eva_mcp::CustomMcpStore::new(dir);
        let mut server = eva_mcp::CustomMcpServer::new_stdio("demo", "Demo", "demo", vec![], vec![]);
        server.enabled = true;
        db.add(server.clone()).unwrap();
        let args = <Typed as clap::Parser>::parse_from(["eva", "--plugin", "custom:demo", "--allow-tool", "custom:demo:lookup"]).args;
        let select = || PluginBridge::from_cli(dir.into(), dir, &args);
        assert!(select().is_err());
        db.remove("demo").unwrap();
        server.approved_command = true;
        db.add(server).unwrap();
        let bridge = select().unwrap().unwrap();
        let acc = &bridge.find_selected("custom:demo").unwrap().account;
        assert!(bridge.allowed[&acc.id].contains("lookup"));
        assert!(bridge.app(acc).is_ok());
        db.set_enabled("demo", false).unwrap();
        assert!(bridge.app(acc).is_err());
        db.set_enabled("demo", true).unwrap();
        std::fs::write(dir.join("eva.toml"), "[agents.eva]\nplugins = []").unwrap();
        assert!(select().is_err());
    }

    #[test]
    fn a_replaced_connection_cannot_reuse_the_loaded_plugin_or_its_grants() {
        let home = tempfile::tempdir().unwrap();
        let (store, id) = saved(home.path(), |_, _| ());
        let bridge = PluginBridge {
            data_dir: home.path().into(),
            selected: usual(&store, home.path()).unwrap(),
            allowed: BTreeMap::new(),
            loaded: Arc::default(),
            only_reads: false,
            browsing: Browsing::default(),
            custom: BTreeMap::new(),
        };
        let request = json!({"plugin":"Pages","tool":"find_articles","arguments":{}});
        assert!(bridge.resolve_call(&request, home.path()).unwrap().is_ok());
        store.set_paused(&id, true).unwrap();
        store.set_paused(&id, false).unwrap();
        assert!(bridge.resolve_call(&request, home.path()).unwrap().is_err());
    }

    #[test]
    fn plugins_do_not_change_what_files_and_commands_may_do() {
        #[derive(clap::Parser)]
        struct Typed {
            #[command(flatten)]
            args: HarnessCommonArgs,
        }
        let home = tempfile::tempdir().unwrap();
        let (store, _) = saved(home.path(), |_, _| ());
        let bridge = Arc::new(PluginBridge {
            data_dir: home.path().into(),
            selected: usual(&store, home.path()).unwrap(),
            allowed: BTreeMap::new(),
            loaded: Arc::default(),
            only_reads: false,
            browsing: Browsing::default(),
            custom: BTreeMap::new(),
        });
        let ask = |tool: &str, kind| ApprovalRequest {
            tool_name: tool.into(), kind, summary: String::new(), arguments: json!({"plugin": "Pages", "tool": "browser_click"}),
        };
        let asking = || Arc::new(LocalAsking::new(home.path().into(), std::sync::mpsc::channel().0, (false, false)));
        for allow in [&[][..], &["--allow", "files"], &["--allow", "all"]] {
            let args = <Typed as clap::Parser>::parse_from(std::iter::once("eva").chain(allow.iter().copied())).args;
            let mut plain = build_approval_gate(&args, None, ApprovalMode::Run, home.path(), asking(), None);
            let mut with = build_approval_gate(&args, Some(Arc::clone(&bridge)), ApprovalMode::Run, home.path(), asking(), None);
            for (tool, kind) in [("write_file", ToolKind::FileWrite), ("run_command", ToolKind::Command), ("read_file", ToolKind::ReadOnly)] {
                assert_eq!(plain.check_outcome(&ask(tool, kind)), with.check_outcome(&ask(tool, kind)), "{allow:?} {tool}");
            }
            // Not even `--allow all` lets a plugin act that nobody allowed.
            let plugin = with.check_outcome(&ask(CALL_PLUGIN_TOOL, ToolKind::Command));
            assert!(matches!(plugin, ApprovalOutcome::RefusedByRule(Some(why)) if why.contains("--allow-tool")), "{allow:?}");
        }
    }

    #[test]
    fn browser_battery_opens_and_reads_public_pages_in_plain_run_and_nothing_more() {
        #[derive(clap::Parser)]
        struct Typed {
            #[command(flatten)]
            args: HarnessCommonArgs,
        }
        let home = tempfile::tempdir().unwrap();
        eva_worklevel::set(home.path(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
        let none = BTreeMap::new();
        let account = store.save_account("playwright", "Browser", &none, &none, None, &[]).unwrap();
        // Simulate `eva batteries install browser` setting Eva's own headless browser on any OS.
        let path = home.path().join(eva_plugins::STORE_FILE);
        let mut doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        doc["accounts"][&account.id]["managed_browser"] = json!(true);
        std::fs::write(&path, doc.to_string()).unwrap();

        let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
        let account = store.account(&account.id).unwrap();
        assert!(account.managed_browser);
        let bridge = Arc::new(PluginBridge {
            data_dir: home.path().into(),
            selected: vec![SelectedPlugin { summary: String::new(), account: account.clone() }],
            allowed: BTreeMap::new(),
            loaded: Arc::default(),
            only_reads: false,
            browsing: Browsing::default(),
            custom: BTreeMap::new(),
        });
        let args = <Typed as clap::Parser>::parse_from(["eva"]).args;
        let asking = Arc::new(LocalAsking::new(home.path().into(), std::sync::mpsc::channel().0, (false, false)));
        let mut gate = build_approval_gate(&args, Some(Arc::clone(&bridge)), ApprovalMode::Run, home.path(), Arc::clone(&asking), None);

        let call = |tool: &str, tool_args: Value| ApprovalRequest {
            tool_name: CALL_PLUGIN_TOOL.into(),
            kind: ToolKind::Command,
            summary: String::new(),
            arguments: json!({ "plugin": "playwright-browser", "tool": tool, "arguments": tool_args }),
        };

        // Public page navigation and page-reading tools work in plain `eva run`.
        assert_eq!(gate.check_outcome(&call("browser_navigate", json!({ "url": "https://93.184.216.34/" }))), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&call("browser_snapshot", json!({}))), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&call("browser_console_messages", json!({ "level": "warning" }))), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&call("browser_network_requests", json!({}))), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&call("browser_wait_for", json!({ "text": "Rust" }))), ApprovalOutcome::Allow);
        assert_eq!(gate.check_outcome(&call("browser_tabs", json!({ "action": "list" }))), ApprovalOutcome::Allow);

        // Private/local/file/risky URLs, file-writing snapshots, and every mutating or code-running tool stay refused.
        for (tool, tool_args) in [
            ("browser_navigate", json!({ "url": "http://127.0.0.1:8080/" })),
            ("browser_navigate", json!({ "url": "http://169.254.169.254/latest/meta-data" })),
            ("browser_navigate", json!({ "url": "http://10.0.0.1/" })),
            ("browser_navigate", json!({ "url": "file:///etc/passwd" })),
            ("browser_navigate", json!({ "url": "https://93.184.216.34/logout" })),
            ("browser_navigate", json!({ "url": "https://93.184.216.34/installer.dmg" })),
            ("browser_snapshot", json!({ "filename": "out.md" })),
            ("browser_take_screenshot", json!({})),
            ("browser_tabs", json!({ "action": "close", "index": 0 })),
            ("browser_click", json!({ "element": "Submit", "ref": "e1" })),
            ("browser_type", json!({ "element": "Box", "ref": "e2", "text": "hi" })),
            ("browser_evaluate", json!({ "function": "() => 1" })),
            ("browser_cookie_list", json!({})),
        ] {
            let outcome = gate.check_outcome(&call(tool, tool_args.clone()));
            assert!(
                matches!(&outcome, ApprovalOutcome::RefusedByRule(Some(why)) if why.contains("--allow-tool")),
                "{tool} {tool_args} should be refused: {outcome:?}"
            );
        }

        // At Safe level or --ask everything, even public browser_navigate is refused.
        eva_worklevel::set(home.path(), eva_worklevel::WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
        assert!(matches!(
            gate.check_outcome(&call("browser_navigate", json!({ "url": "https://93.184.216.34/" }))),
            ApprovalOutcome::RefusedByRule(_)
        ));
        eva_worklevel::set(home.path(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();

        // An explicitly turned-off tool stays off.
        let off = AccessChange { tools: BTreeMap::from([("browser_navigate".into(), Some(Rule::Off))]), ..AccessChange::default() };
        store.change_access(&account.id, &off).unwrap();
        assert!(matches!(
            &gate.check_outcome(&call("browser_navigate", json!({ "url": "https://93.184.216.34/" }))),
            ApprovalOutcome::RefusedByRule(Some(why)) if why.contains("is off")
        ));

        // Hostname resolution check (public IP allowed, private IP refused) and unmanaged browser refused.
        struct FakeResolver(std::net::IpAddr);
        impl eva_webtools::HostResolver for FakeResolver {
            fn resolve(&self, _host: &str, port: u16) -> Result<Vec<std::net::SocketAddr>, eva_webtools::WebError> {
                Ok(vec![std::net::SocketAddr::new(self.0, port)])
            }
        }
        let reset = AccessChange { tools: BTreeMap::from([("browser_navigate".into(), None)]), ..AccessChange::default() };
        store.change_access(&account.id, &reset).unwrap();
        let nav_args = json!({ "plugin": "playwright-browser", "tool": "browser_navigate", "arguments": { "url": "https://www.rust-lang.org" } });
        let resolved = bridge.resolve_call(&nav_args, home.path()).unwrap().unwrap();
        assert!(resolved.opens_or_reads_public_page_with(&nav_args, &FakeResolver("93.184.216.34".parse().unwrap())));
        assert!(!resolved.opens_or_reads_public_page_with(&nav_args, &FakeResolver("127.0.0.1".parse().unwrap())));
        let mut unmanaged = resolved;
        unmanaged.battery_browser = false;
        assert!(!unmanaged.opens_or_reads_public_page_with(&nav_args, &FakeResolver("93.184.216.34".parse().unwrap())));
    }

    #[test]
    fn start_count_matches_plugins_and_leaves_out_evas_own_browser() {
        let home = tempfile::tempdir().unwrap();
        let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
        let mut browser = store.save_account("playwright", "Browser", &BTreeMap::new(), &BTreeMap::new(), None, &[]).unwrap();
        browser.ready = true;
        let unready = store.save_account("github", "Work", &BTreeMap::new(), &BTreeMap::new(), None, &[]).unwrap();
        assert!(!unready.ready);
        let ready = store.save_account("free-search", "Pages", &BTreeMap::new(), &BTreeMap::new(), None, &[]).unwrap();
        assert!(ready.ready);

        let bridge = |accounts: Vec<AccountView>| PluginBridge {
            data_dir: home.path().into(),
            selected: accounts.into_iter().map(|account| SelectedPlugin { summary: String::new(), account }).collect(),
            allowed: BTreeMap::new(),
            loaded: Arc::default(),
            only_reads: false,
            browsing: Browsing::default(),
            custom: BTreeMap::new(),
        };
        let only_browser = bridge(vec![browser.clone()]);
        assert_eq!(only_browser.count(), 0, "Eva's own browser is not counted as a connected plugin");
        assert!(only_browser.catalogue_prompt_section().unwrap().contains("playwright"), "the model still gets it");
        assert_eq!(bridge(vec![browser.clone(), unready]).count(), 0, "an unready plugin is not counted as connected");
        assert_eq!(bridge(vec![browser, ready]).count(), 1);
    }
}

//! One Chat engine and account per stdio server. This handler has no workspace
//! methods, custom-server fallback, account lookup by label, or general proxy.

use super::{convert_call_tool_result, CliProgramLookup, McpServeArgs};
use eva_mcp::server::{serve_stdio, BoxFuture, McpServerError, McpServerHandler, ServerToolResult};
use eva_mcp::{McpClient, McpToolDef, ServerInfo};
use eva_plugins::access::{Caller, Says, Who};
use eva_plugins::sort::surely_reads;
use eva_plugins::{AccountRecord, ChainedVault, PluginStore};
use serde_json::Value;
use std::{io, path::PathBuf, process::ExitCode, sync::OnceLock, time::Duration};

const REFUSED: &str = "Check this account’s tool permissions and Chat sharing in Plugins.";

#[derive(Clone, Copy)]
pub(super) enum Engine {
    Omp,
    Pi,
    Codex,
    Claude,
}

impl Engine {
    fn scoped(self) -> bool {
        matches!(self, Self::Codex | Self::Claude)
    }

    fn accounts(
        self,
        store: &PluginStore<ChainedVault>,
    ) -> Result<Vec<AccountRecord>, eva_plugins::Error> {
        match self {
            Self::Omp => store.omp_chat_accounts(),
            Self::Pi => store.pi_chat_accounts(),
            Self::Codex => store.codex_chat_accounts(),
            Self::Claude => store.claude_chat_accounts(),
        }
    }

    fn tools(self, account: &AccountRecord) -> &[String] {
        match self {
            Self::Omp => &account.enabled.omp_chat_tools,
            Self::Pi => &account.enabled.pi_chat_tools,
            Self::Codex => &account.enabled.codex_chat_tools,
            Self::Claude => &account.enabled.claude_chat_tools,
        }
    }
}

struct SharedPlugin {
    engine: Engine,
    store: PluginStore<ChainedVault>,
    account: AccountRecord,
    project: Option<PathBuf>,
    read_only: bool,
    upstream: OnceLock<Result<Upstream, &'static str>>,
}

struct Upstream {
    client: McpClient,
    tools: Vec<McpToolDef>,
    /// The saved account once this list was kept with it.
    account: AccountRecord,
}

impl Drop for Upstream {
    fn drop(&mut self) {
        let _ = self.client.shutdown();
    }
}

impl SharedPlugin {
    fn open(
        dir: PathBuf,
        id: &str,
        args: &McpServeArgs,
        engine: Engine,
    ) -> Result<Self, &'static str> {
        let store = PluginStore::open_default(dir).map_err(|_| REFUSED)?;
        let account = engine
            .accounts(&store)
            .map_err(|_| REFUSED)?
            .into_iter()
            .find(|row| row.id == id)
            .ok_or(REFUSED)?;
        // A new grant between planning a turn and the helper's first read
        // must not change its exposed tools, even without a read-only filter.
        let project = args.chat_project.clone().or_else(|| args.omp_folder.clone());
        if args.omp_folder.as_deref().is_some_and(|p| !account.automatic_omp(p)) {
            return Err(REFUSED);
        }
        if engine.scoped()
            && (args.chat_tools.as_ref() != Some(&engine.tools(&account).join(","))
                || !account.allows_chat_project(project.as_deref()))
        {
            return Err(REFUSED);
        }
        Ok(Self {
            engine,
            store,
            read_only: args.read_only || ((engine.scoped() || args.omp_folder.is_some()) && account.read_only),
            project,
            account,
            upstream: OnceLock::new(),
        })
    }

    // Clients can make multiple protocol probes before asking for tools. A probe
    // alone must not read a credential or start a local package.
    fn connect(&self) -> Result<Upstream, &'static str> {
        let mut cfg = self
            .store
            .mcp_config(&self.account.id, &CliProgramLookup)
            .map_err(|_| REFUSED)?;
        eva_plugins::vendor_cli::forward_profile(&self.account.service, &mut cfg);
        if !self.unchanged() {
            return Err(REFUSED);
        }
        cfg.timeouts.initialize = Duration::from_secs(35);
        let client = McpClient::connect(&cfg)
            .map_err(|_| "Could not connect to the plugin. Test the connection in Plugins.")?;
        let mut server = Upstream {
            client,
            tools: Vec::new(),
            account: self.account.clone(),
        };
        let tools = server
            .client
            .list_tools()
            .map_err(|_| "Could not list the shared tools. Test the connection in Plugins.")?;
        // A tool that changed since the person looked asks first, and nobody can be asked here.
        let id = &self.account.id;
        let app = self.store.saw_tools(id, &tools).or_else(|_| self.store.app(id)).map_err(|_| REFUSED)?;
        server.account = self
            .saved()
            .filter(|now| now.native_revision == self.account.native_revision && now.read_only == self.account.read_only)
            .ok_or(REFUSED)?;
        if self.engine.scoped() {
            let mut seen = std::collections::BTreeSet::new();
            if tools.iter().any(|tool| {
                self.engine.tools(&self.account).contains(&tool.name) && !seen.insert(&tool.name)
            }) {
                return Err(REFUSED);
            }
        }
        server.tools = tools
            .into_iter()
            .filter(|tool| {
                self.engine.tools(&self.account).contains(&tool.name)
                    && self.engine.tools(&server.account).contains(&tool.name)
                    && app.allows(tool)
                    && (!self.read_only || surely_reads(&self.account.service, tool))
            })
            .collect();
        // A selected server with no usable tools must fail startup. Codex
        // otherwise treats the empty inventory as a successful connection.
        if self.engine.scoped() && server.tools.is_empty() {
            return Err(REFUSED);
        }
        Ok(server)
    }

    /// What the person chose for this call at this moment.
    fn allows(&self, tool: &McpToolDef, arguments: &Value) -> bool {
        let caller = Caller { who: Who::Helper, only_reads: self.read_only };
        let folder = self.project.clone().unwrap_or_default();
        self.store.app(&self.account.id).is_ok_and(|app| app.decide(tool, arguments, &folder, &caller).says == Says::Allow)
    }

    // Re-check the saved account on every request. Revocations take effect
    // immediately. Additional tools need a fresh connection.
    fn unchanged(&self) -> bool {
        let account = self.upstream.get().and_then(|up| up.as_ref().ok()).map_or(&self.account, |up| &up.account);
        let allowed = match self.engine {
            Engine::Omp => self.project.as_deref().is_none_or(|p| account.automatic_omp(p)),
            Engine::Pi => true,
            Engine::Codex | Engine::Claude => account.allows_chat_project(self.project.as_deref()),
        };
        allowed && self.saved().as_ref() == Some(account)
    }

    fn saved(&self) -> Option<AccountRecord> {
        self.engine.accounts(&self.store).ok()?.into_iter().find(|row| row.id == self.account.id)
    }
}

impl McpServerHandler for SharedPlugin {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: format!("eva-{}", self.account.service),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        }
    }

    fn supports_resources(&self) -> bool {
        false
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        let tools = if self.unchanged() {
            self.upstream
                .get_or_init(|| self.connect())
                .as_ref()
                .map(|server| {
                    if self.unchanged() {
                        server.tools.clone()
                    } else {
                        Vec::new()
                    }
                })
                .map_err(|message| McpServerError::internal(*message))
        } else {
            Ok(Vec::new())
        };
        Box::pin(std::future::ready(tools))
    }

    fn call_tool(
        &self,
        name: String,
        arguments: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        let permitted = self
            .upstream
            .get()
            .and_then(|upstream| upstream.as_ref().ok())
            .filter(|server| server.tools.iter().any(|tool| tool.name == name && self.allows(tool, &arguments)) && self.unchanged());
        let result = if let Some(server) = permitted {
            server
                .client
                .call_tool(&name, arguments, None, None)
                .map(convert_call_tool_result)
                .unwrap_or_else(|_| ServerToolResult::error_text("The shared plugin call failed."))
        } else {
            ServerToolResult::error_text(REFUSED)
        };
        Box::pin(std::future::ready(Ok(result)))
    }
}

pub(super) fn serve(
    dir: PathBuf,
    id: &str,
    args: &McpServeArgs,
    engine: Engine,
) -> io::Result<ExitCode> {
    let server = SharedPlugin::open(std::path::absolute(dir)?, id, args, engine)
        .map_err(io::Error::other)?;
    // This dedicated process serves no workspace. Launch packages from the
    // installation directory so a project cannot supply local package files.
    let exe = std::env::current_exe()?;
    std::env::set_current_dir(exe.parent().ok_or_else(|| io::Error::other(REFUSED))?)?;
    serve_stdio(&server, io::stdin().lock(), io::stdout().lock()).map_err(io::Error::other)?;
    Ok(ExitCode::SUCCESS)
}

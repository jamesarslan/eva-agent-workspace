//! The apps shared with Eva, in a Work session of Eva Native. They follow the same choices as in
//! Chat: only accounts the agent may use, and a question before each tool the person did not allow.
use super::*;
use crate::chat_route::NativeScope;

/// The name an app call has when Work asks about it.
pub(crate) const PLUGIN_CALL: &str = "use_plugin_tool";

pub(crate) struct WorkPlugins(Arc<PluginSession>);

impl WorkPlugins {
    /// The apps of one turn, or `None` when there are none. They start when the model needs them
    /// and stop with the turn. `ask` decides about each call that is not allowed yet. What the person
    /// should know goes to `notices`.
    pub(crate) fn open(
        data_dir: &Path,
        policy: &PluginSelection,
        scope: Option<&NativeScope>,
        notices: &Arc<Mutex<Vec<MessageNotice>>>,
        (agent, folder): (&str, &Path),
        failures: eva_mcp::FailureMemory,
        (mark, mode): (String, impl Fn() -> Mode + Send + Sync + 'static),
        ask: impl Fn(&ApprovalRequest, &AppCall, &AtomicBool) -> ApprovalOutcome + Send + Sync + 'static,
    ) -> Option<Self> {
        let asks = Asks::Work { agent: agent.into(), folder: folder.into(), ask: Arc::new(ask) };
        let mut work = Self::with_loader(default_plugin_loader(data_dir)?, policy, scope, notices, asks)?;
        let session = Arc::get_mut(&mut work.0)?;
        session.failures = failures;
        session.work_browser = Some(playwright::WorkBrowser {
            mode: Box::new(mode),
            serves: Box::new(move |port| eva_webtools::served::by_mark(port, &mark)),
            files: Default::default(),
        });
        Some(work)
    }

    pub(super) fn with_loader(loader: Arc<dyn PluginLoader>, policy: &PluginSelection, scope: Option<&NativeScope>, notices: &Arc<Mutex<Vec<MessageNotice>>>, asks: Asks) -> Option<Self> {
        let candidates = work_apps(loader.as_ref(), policy, scope);
        if candidates.is_empty() {
            return None;
        }
        let session = PluginSession::without_chat(loader, candidates, Arc::clone(notices), asks, Arc::default());
        Some(Self(Arc::new(session)))
    }

    pub(crate) fn prompt(&self) -> String {
        let mut words = self.0.system_prompt_block();
        if self.0.candidates.iter().any(|a| a.consent.playwright) {
            words.push_str("\nFor a static project HTML preview use Playwright browser_navigate with its file URL. Eva serves the page privately for this turn. For a live app use the loopback server started by a command of this Work session.");
        }
        words
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.0.candidates.iter().map(|c| c.plugin_name.clone()).collect()
    }

    pub(crate) fn ready(&self) -> Vec<(String, String)> {
        self.0.ready()
    }

    pub(crate) fn tools(&self) -> Vec<Box<dyn Tool>> {
        vec![
            Box::new(LoadPluginToolsTool { session: Arc::clone(&self.0) }),
            Box::new(UsePluginTool { session: Arc::clone(&self.0) }),
        ]
    }

    /// A backup model that may only read uses only the tools that read.
    pub(crate) fn set_read_only(&self, on: bool) {
        self.0.lane_read_only.store(on, Ordering::Relaxed);
    }
}

/// The apps an agent may use in Work. The person's own Chrome belongs to chats, where they watch it.
pub(crate) fn work_apps(loader: &dyn PluginLoader, policy: &PluginSelection, scope: Option<&NativeScope>) -> Vec<PluginCandidate> {
    let mut apps = loader.chat_candidates(policy);
    apps.retain(|c| !c.my_chrome && scope.is_none_or(|scope| scope.allows(&c.account_id)));
    apps
}

impl PluginSession {
    /// The accounts of this answer, each with its name for `load_tools`.
    pub(super) fn ready(&self) -> Vec<(String, String)> {
        self.candidates.iter().map(|c| (c.account_id.clone(), c.key.clone())).collect()
    }
}

//! One call of an app's tool in Chat, Work and routines: whether it runs, asks or is off, and what
//! its question says. The answer itself comes from `eva_plugins::access`.
use super::*;
use crate::secret_values;
use eva_plugins::access::{Answer, Caller, Rule, Says, Who};
use eva_plugins::known::{in_words, AccessChange};
use eva_plugins::sort::Group;
use serde::{Deserialize, Serialize};

/// The values a question shows. The others are under Details, where nothing is shortened.
const SHOWN: usize = 6;
const VALUE_CHARS: usize = 240;
pub(super) const CHANGED: &str = "Plugin access changed. Review the account in Plugins and try again.";

/// What the question about an app's tool shows, the same in Chat and in Work.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppCard {
    /// The app, with the account when it has another name.
    pub name: String,
    /// The tool in words.
    pub title: String,
    /// The tool's own name, because an app can give it any title.
    pub tool: String,
    /// Each value with its name in words.
    pub values: Vec<(String, String)>,
    /// How many more there are under Details.
    pub more: usize,
    /// One of the values is shorter than it is, and only `arguments` has all of it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short: bool,
    pub arguments: String,
    /// The account that "Always allow this tool" is saved for. Empty when that is not offered.
    pub always: String,
    /// Methods the person can approve for this chat or live Work session.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub read_scope: String,
}

impl AppCard {
    fn new(name: String, answer: &Answer, def: &McpToolDef, arguments: &Value, account: &str) -> Self {
        let (values, more, short) = values(def, arguments);
        let nothing = arguments.as_object().is_none_or(serde_json::Map::is_empty);
        Self {
            name,
            title: answer.tool.title(),
            tool: def.name.clone(),
            values,
            more,
            short,
            arguments: if nothing { String::new() } else { serde_json::to_string_pretty(&in_full(arguments)).unwrap_or_default() },
            always: if answer.always { account.into() } else { String::new() },
            read_scope: String::new(),
        }
    }

    pub fn action(&self) -> String {
        one_line(&format!("{}: {}", self.name, self.title))
    }

    /// The question where only text can be shown.
    pub fn text(&self) -> String {
        let [name, title, tool] = [&self.name, &self.title, &self.tool].map(|text| eva_approvals::visible_name(text));
        let named = if title == tool { String::new() } else { format!(" ({tool})") };
        format!("{name}: {title}{named}\n{}", self.arguments).trim_end().into()
    }

    /// Write out what a screen would hide.
    pub fn write_out(&mut self) {
        let Self { name, title, tool, values, arguments, read_scope, .. } = self;
        *read_scope = eva_approvals::visible_name(read_scope);
        for text in [name, title, tool].into_iter().chain(values.iter_mut().map(|(name, _)| name)) {
            *text = eva_approvals::visible_name(text);
        }
        for (_, value) in values {
            *value = eva_approvals::visible(value);
        }
        *arguments = eva_approvals::visible_command(arguments);
    }

    /// Hide what no question may keep.
    pub fn scrub(&mut self, safe: impl Fn(&str) -> String) {
        let Self { name, title, tool, values, arguments, read_scope, .. } = self;
        *read_scope = safe(read_scope);
        for text in [name, title, tool, arguments].into_iter().chain(values.iter_mut().flat_map(|(name, value)| [name, value])) {
            *text = safe(text);
        }
    }
}

/// The values a person needs to decide: those the tool cannot do without come first.
/// Then how many more there are, and whether one of them is not whole.
fn values(def: &McpToolDef, arguments: &Value) -> (Vec<(String, String)>, usize, bool) {
    let Some(given) = arguments.as_object() else { return Default::default() };
    let must: Vec<&str> = def.input_schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let mut names: Vec<&String> = given.keys().collect();
    names.sort_by_key(|name| must.iter().position(|m| m == name).unwrap_or(must.len()));
    let mut all = Vec::new();
    for name in names {
        match &given[name] {
            _ if looks_like_secret_key(name) => all.push((in_words(name), "hidden".to_string())),
            Value::Object(inner) => all.extend(inner.iter().filter(|(name, _)| !looks_like_secret_key(name)).filter_map(|(part, value)| {
                Some((format!("{}, {}", in_words(name), in_words(part).to_lowercase()), plain_value(value)?))
            })),
            value => all.extend(plain_value(value).map(|value| (in_words(name), value))),
        }
    }
    let more = all.len().saturating_sub(SHOWN);
    all.truncate(SHOWN);
    let short = given.values().any(|value| !is_plain(value));
    (all, more, short)
}

/// Whether [`plain_value`] says all of it. An empty value is one, too: it can clear a text.
fn is_plain(value: &Value) -> bool {
    let whole = |text: &str| !text.is_empty() && shorten_str(text, VALUE_CHARS) == text;
    match value {
        Value::Null => false,
        Value::String(text) => whole(text),
        // A comma inside an item would make two of it.
        Value::Array(items) => {
            let texts: Option<Vec<&str>> = items.iter().map(|item| item.as_str().filter(|text| whole(text) && !text.contains(','))).collect();
            texts.is_some_and(|texts| whole(&texts.join(", ")))
        }
        Value::Object(fields) => !fields.is_empty() && fields.iter().all(|(name, value)| !looks_like_secret_key(name) && !value.is_object() && is_plain(value)),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

/// A value in a line. `None` for one that only Details can show, or that is empty.
fn plain_value(value: &Value) -> Option<String> {
    let text = match value {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        Value::Bool(yes) => if *yes { "Yes" } else { "No" }.into(),
        Value::Number(number) => number.to_string(),
        Value::Array(items) => {
            let plain: Option<Vec<&str>> = items.iter().map(Value::as_str).collect();
            plain.map_or_else(|| format!("{} items", items.len()), |items| items.join(", "))
        }
        Value::Object(fields) => format!("{} values", fields.len()),
    };
    Some(shorten_str(&text, VALUE_CHARS)).filter(|text| !text.is_empty())
}

/// One call that a person is asked about.
pub(crate) struct AppCall {
    pub card: AppCard,
    pub step: Step,
    /// What a yes for the session covers, and how to say that. `None` where each call asks.
    pub session: Option<(String, String)>,
    pub reads: Option<eva_approvals::ScopedGrant>,
    /// The account and the tool as it is now. A changed tool is another tool.
    pub which: String,
}

impl AppCall {
    fn new(account: &PluginCandidate, answer: &Answer, def: &McpToolDef, arguments: &Value) -> Self {
        let card = AppCard::new(account.consent.name(&account.plugin_name), answer, def, arguments, &account.account_id);
        let covers = format!("{}:{}", def.name, answer.tool.print);
        let reads = answer.session_reads.clone();
        // A read that failed the scope checks cannot fall back to a broader
        // tool allowance. My Chrome has its own check for each page action.
        let sorted = &answer.tool.sorted;
        let ordinary = sorted.group != Group::Reads && !sorted.unsure && !sorted.destructive;
        let session = ((ordinary || account.my_chrome) && eva_approvals::asked_each_time(&answer.step.findings).is_none())
            .then(|| session_allow_for_plugin_tool(&account.consent.scope, &card.name, &covers, &card.title))
            .flatten();
        Self { card, step: answer.step.clone(), session, reads, which: format!("{}:{covers}", account.account_id) }
    }
}

/// The switch stops the question together with whoever made the call.
pub(super) type AskInWork = Arc<dyn Fn(&ApprovalRequest, &AppCall, &AtomicBool) -> ApprovalOutcome + Send + Sync>;

/// Who answers a question about an app, and for which agent and folder the calls run.
pub(super) enum Asks {
    Chat(ApprovalContext),
    /// Work has its own card and looks at its mode itself.
    Work { agent: String, folder: PathBuf, ask: AskInWork },
    /// A routine. Nobody watches, so only what the person allowed runs.
    Nobody { agent: String, folder: PathBuf, refused: Arc<Mutex<Vec<String>>> },
}

impl PluginSession {
    /// What the person's choices say about this call at this moment.
    fn judged(&self, account: &PluginCandidate, def: &McpToolDef, arguments: &Value) -> Result<Answer, ToolOutput> {
        self.check_consent(account).map_err(ToolOutput::err)?;
        let app = self.loader.app(account).map_err(|_| ToolOutput::err(CHANGED))?;
        let (who, folder) = match &self.asks {
            Asks::Chat(chat) => (Who::Agent { id: &chat.dot_id, chat: Some(&chat.thread_id), mode: chat.mode() }, chat.workspace_path.as_path()),
            Asks::Work { agent, folder, .. } => (Who::Agent { id: agent, chat: None, mode: Mode::Strict }, folder.as_path()),
            Asks::Nobody { agent, folder, .. } => (Who::Routine { agent }, folder.as_path()),
        };
        let mut answer = app.decide(def, arguments, folder, &Caller { who, only_reads: self.lane_read_only.load(Ordering::Relaxed) });
        if account.consent.playwright {
            // Only the bundled browser gets Work's live mode. Other app
            // tools still go through the ordinary per-call Work decision.
            let who = match (&self.asks, &self.work_browser) {
                (Asks::Work { agent, .. }, Some(browser)) =>
                    Who::Agent { id: agent, chat: None, mode: (browser.mode)() },
                _ => who,
            };
            playwright::navigation(&mut answer, def, arguments, &app, who, &eva_webtools::SystemResolver,
                |raw| self.work_browser.as_ref().is_some_and(|browser| browser.owns(raw, folder)));
        }
        if answer.says == Says::Off { Err(self.refused(account, &answer)) } else { Ok(answer) }
    }

    fn refused(&self, account: &PluginCandidate, answer: &Answer) -> ToolOutput {
        let action = one_line(&format!("{}: {}", account.plugin_name, answer.tool.title()));
        if let Asks::Nobody { refused, .. } = &self.asks {
            if let Ok(mut list) = refused.lock() {
                list.push(format!("{action} did not run. {}", answer.why));
            }
        }
        ToolOutput { content: format!("Cannot use {action}. {} Go on without it.", answer.why), summary: format!("Not allowed: {action}"), is_error: true, pictures: Vec::new(), change: None }
    }

    /// Whether this call may run, after a question where one is needed.
    pub(super) fn allowed(&self, account: &PluginCandidate, def: &McpToolDef, arguments: &Value, cancel: &AtomicBool) -> Result<(), ToolOutput> {
        let answer = self.judged(account, def, arguments)?;
        if answer.chosen {
            return Ok(());
        }
        match &self.asks {
            Asks::Chat(chat) => self.ask_in_chat(chat, account, &answer, def, arguments)?,
            Asks::Work { ask, .. } => ask_in_work(ask, &AppCall::new(account, &answer, def, arguments), arguments, cancel)?,
            Asks::Nobody { .. } => return Err(self.refused(account, &answer)),
        }
        // The person may have switched the tool or the app off while the question stood.
        let current = self.judged(account, def, arguments)?;
        // A public name may resolve to a private address on the second check.
        // A previous decision for a public page cannot authorize that change.
        let check_address = |a: &Answer| a.step.findings.iter().any(|f| f.reason == reason::CHECK_ADDRESS);
        if check_address(&current) && !check_address(&answer) {
            return Err(ToolOutput::err("The page address needs a new check. Ask before opening it."));
        }
        Ok(())
    }

    fn ask_in_chat(&self, chat: &ApprovalContext, account: &PluginCandidate, answer: &Answer, def: &McpToolDef, arguments: &Value) -> Result<(), ToolOutput> {
        let AppCall { card, step, mut session, reads, .. } = AppCall::new(account, answer, def, arguments);
        let real = secret_values::in_call(&chat.db, PLUGIN_CALL, arguments).then_some(reason::SECRET_VALUE);
        let fallback = eva_approvals::why(chat.mode(), &step);
        let mut facts = card::Facts::new(step.clone(), fallback.as_deref().unwrap_or(reason::PLUGIN));
        facts.step = step.with(real);
        let (action, text) = if account.my_chrome {
            // A step that can change something in the person's own browser is never covered.
            if !eva_plugins::my_chrome::only_reads(&def.name, arguments) {
                session = None;
            }
            let title = my_chrome::plain_title(&def.name).unwrap_or(&def.name);
            let shown = format!("{}: {title}\n{}", card.name, self.chrome_seen.card(arguments));
            (one_line(&format!("{}: {title}", account.plugin_name)), shown.trim_end().to_string())
        } else {
            facts.plugin_reads = reads;
            facts.app = Some(card.clone());
            (card.action(), card.text())
        };
        let id = format!("{}__{}", account.key, def.name);
        let prompt = ApprovalPrompt {
            event_tool_name: PLUGIN_CALL.into(),
            title: action.clone(),
            action_label: action.clone(),
            summary: format!("Use {action}"),
            body: text.clone(),
            detail: text,
            fingerprint: format!("plugin:{}:{}:{}", account.consent.scope, def.name, canonical_json(arguments)),
            step_key: approval_step_key(&id, arguments),
            tool: id,
            session_allow: session,
            facts,
        };
        answered(chat.ask(prompt), &action)
    }
}

fn ask_in_work(ask: &AskInWork, call: &AppCall, arguments: &Value, cancel: &AtomicBool) -> Result<(), ToolOutput> {
    let action = call.card.action();
    let request = ApprovalRequest { tool_name: PLUGIN_CALL.into(), kind: ToolKind::Command, summary: action.clone(), arguments: arguments.clone() };
    answered(ask(&request, call, cancel), &action)
}

fn answered(answer: ApprovalOutcome, action: &str) -> Result<(), ToolOutput> {
    if answer == ApprovalOutcome::Allow {
        return Ok(());
    }
    let (why, summary) = card::not_run(&answer, action);
    Err(ToolOutput { content: format!("Cannot use {action}: {why}."), summary, is_error: true, pictures: Vec::new(), change: None })
}

/// Keep "Always allow this tool" from a question. What deletes, sends or pays gets this only on
/// the app's page.
pub(crate) fn always_allow(data_dir: &Path, card: &AppCard) -> Result<(), String> {
    let refused = || "This tool cannot be allowed for good here. Allow it once, or change it in Plugins.".to_string();
    if card.always.is_empty() {
        return Err(refused());
    }
    let store = PluginStore::with_default_catalog(data_dir, eva_plugins::UnavailableVault).map_err(|e| e.to_string())?;
    let App { account, known } = store.app(&card.always).map_err(|e| e.to_string())?;
    if known.group_of(&account.service, &card.tool) == Group::Danger {
        return Err(refused());
    }
    let change = AccessChange { tools: BTreeMap::from([(card.tool.clone(), Some(Rule::Allow))]), ..AccessChange::default() };
    store.change_access(&account.id, &change).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a terminal there are no Details to open, so the short list has to be all of the call or
    /// say that it is not.
    #[test]
    fn a_short_list_of_values_says_when_it_is_not_all_of_the_call() {
        let def: McpToolDef = serde_json::from_value(json!({"name": "update_page", "inputSchema": {"required": ["page"]}})).unwrap();
        let short = |arguments: Value| values(&def, &arguments).2;
        for whole in [json!({"page": "Notes", "pin": true, "rank": 3, "labels": ["new", "open"], "place": {"folder": "Work"}}), json!({})] {
            assert!(!short(whole.clone()), "{whole}");
        }
        for value in [
            json!(""), json!(null), json!([]), json!({}), json!({"text": ""}), json!("one\ntwo"), json!("x".repeat(VALUE_CHARS + 1)),
            json!(["one", ""]), json!(["one\ntwo"]), json!(["one, two"]), json!([1, 2]), json!({"api_key": "k"}), json!({"in": {"it": 1}}),
        ] {
            assert!(short(json!({"page": "Notes", "description": value})), "{value}");
        }
    }
}

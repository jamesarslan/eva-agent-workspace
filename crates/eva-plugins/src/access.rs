//! What an agent may do with a connected app: Allow, Ask or Off.
//!
//! [`App::decide`] is the only place that answers this. Chat, Work, routines, the other programs,
//! the terminal and the page all read the answer from here.

use std::collections::BTreeMap;
use std::path::Path;

use eva_approvals::{decide, judge_plugin, reason, Mode, ScopedGrant, Step, Verdict};
use eva_mcp::McpToolDef;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::known::{Known, KnownTool};
use crate::my_chrome;
use crate::sort::{Group, Mark, Sorted};
use crate::store::{AccountEnabled, AccountRecord, AccountView};

mod report;
pub use report::{GroupRow, ProgramRow, Report, ToolRow};

/// The three words of the page and the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Allow,
    #[default]
    Ask,
    Off,
}

impl Rule {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Allow => "Allow",
            Self::Ask => "Ask",
            Self::Off => "Off",
        }
    }
}

/// What was chosen for one tool, where it differs from its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Own {
    Allow,
    Ask,
    Off,
    /// It ran without a question before there were groups.
    Before,
}

impl From<Rule> for Own {
    fn from(rule: Rule) -> Self {
        match rule {
            Rule::Allow => Self::Allow,
            Rule::Ask => Self::Ask,
            Rule::Off => Self::Off,
        }
    }
}

/// What a person chose for an account. The default asks about everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    #[serde(default)]
    pub reads: Rule,
    #[serde(default)]
    pub changes: Rule,
    /// Deletes, sends or pays.
    #[serde(default)]
    pub danger: Rule,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, Own>,
}

impl Access {
    /// A known read tool can be offered even if it still needs approval.
    pub fn offers_read(&self, tool: &str) -> bool {
        match self.tools.get(tool) {
            Some(Own::Off) => false,
            Some(_) => true,
            None => self.reads != Rule::Off,
        }
    }

    /// A single catalogue line for a connected reader. Callers check that the
    /// account is ready and shared with the agent for this conversation.
    pub fn reader_hint(&self, service: &str) -> Option<&'static str> {
        match service {
            "gmail-read" | "gmail-imap-read" if self.offers_read("check_mail_access") =>
                Some("Gmail. For access questions use check_mail_access only. Use list_recent_mail only when asked for messages. Do not look for credentials or use another program to bypass permissions."),
            "icloud-read" | "outlook-read" if self.offers_read("check_mail_access") =>
                Some("For access questions use check_mail_access only. Use list_recent_mail only when asked for messages."),
            "context7" if self.offers_read("resolve-library-id") && self.offers_read("query-docs") =>
                Some("For current library docs use resolve-library-id, then query-docs. Send only public details."),
            "firecrawl-local" if self.offers_read(crate::firecrawl_local::READ) =>
                Some("Use firecrawl_read_page for Markdown from one public URL. No search or login."),
            _ => None,
        }
    }

    /// What an app of the catalogue starts with: it reads alone and asks before changes.
    pub fn reading() -> Self {
        Self { reads: Rule::Allow, ..Self::default() }
    }

    /// The choices of an account from before there were groups. Nobody gains anything: what ran
    /// without a question still does, and everything else asks.
    pub(crate) fn from_before(allowed: &[String]) -> Self {
        Self { tools: allowed.iter().map(|name| (name.clone(), Own::Before)).collect(), ..Self::default() }
    }

    pub fn group(&self, group: Group) -> Rule {
        match group {
            Group::Reads => self.reads,
            Group::Changes => self.changes,
            Group::Danger => self.danger,
        }
    }

    pub fn set_group(&mut self, group: Group, rule: Rule) {
        match group {
            Group::Reads => self.reads = rule,
            Group::Changes => self.changes = rule,
            Group::Danger => self.danger = rule,
        }
    }

    /// What holds for this tool, and why it asks although its group is allowed.
    pub fn rule(&self, tool: &KnownTool) -> (Rule, Option<&'static str>) {
        let sorted = &tool.sorted;
        let new = |rule| if rule == Rule::Allow && tool.fresh() { (Rule::Ask, Some(reason::PLUGIN_NEW)) } else { (rule, None) };
        match self.tools.get(&tool.name) {
            Some(Own::Allow) => new(Rule::Allow),
            Some(Own::Ask) => (Rule::Ask, None),
            Some(Own::Off) => (Rule::Off, None),
            // The older button trusted the label of the app, and this one was wrong.
            Some(Own::Before) if sorted.group == Group::Danger && tool.says_reads => (Rule::Ask, None),
            Some(Own::Before) => new(Rule::Allow),
            None => match self.follows(sorted) {
                (Rule::Allow, _) => new(Rule::Allow),
                other => other,
            },
        }
    }

    /// What its row means for a tool without a choice of its own.
    fn follows(&self, sorted: &Sorted) -> (Rule, Option<&'static str>) {
        match self.group(sorted.group) {
            Rule::Allow if sorted.unsure => (Rule::Ask, Some(reason::PLUGIN_UNSURE)),
            Rule::Allow if sorted.destructive && sorted.group == Group::Changes => (Rule::Ask, Some(reason::PLUGIN_DESTRUCTIVE)),
            rule => (rule, None),
        }
    }
}

/// Who calls a tool. Only where a person can answer is there a mode.
#[derive(Debug, Clone, Copy)]
pub enum Who<'a> {
    /// An agent of Eva in a chat or a Work session. Its own list of apps was applied when it was
    /// offered this one.
    Agent { id: &'a str, chat: Option<&'a str>, mode: Mode },
    /// `eva chat` and `eva run`, where the person names the apps.
    Terminal { mode: Mode },
    /// A routine. The person chose its apps, and nobody watches.
    Routine { agent: &'a str },
    /// The helper that Eva starts for one account in a chat of another program. Eva checked the
    /// person's choice for that program before.
    Helper,
    /// A program outside Eva, through `eva mcp serve` or Eva's own tool server.
    Outside,
}

impl Who<'_> {
    fn mode(&self) -> Option<Mode> {
        match self {
            Self::Agent { mode, .. } | Self::Terminal { mode } => Some(*mode),
            Self::Routine { .. } | Self::Helper | Self::Outside => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Caller<'a> {
    pub who: Who<'a>,
    /// A read-only agent, the Safe level or a backup model that may only read.
    pub only_reads: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    Allow,
    Ask,
    Off,
}

/// The answer to "may this call run?".
#[derive(Debug, Clone)]
pub struct Answer {
    pub says: Says,
    /// The person's own choice for this app lets it run, whatever the mode.
    pub chosen: bool,
    /// Why it may not run, for the agent and the person.
    pub why: String,
    /// The tool as Eva knows it now.
    pub tool: KnownTool,
    /// The step as the modes judge it.
    pub step: Step,
    /// Whether a card may offer "Always allow this tool".
    pub always: bool,
    /// Only for an interactive call with its actual, currently listed definition.
    pub session_reads: Option<ScopedGrant>,
}

impl Answer {
    fn by_mode(mode: Mode, tool: &KnownTool, step: Step, always: bool) -> Self {
        let says = if decide(mode, &step) == Verdict::Run { Says::Allow } else { Says::Ask };
        Self { says, chosen: false, why: String::new(), tool: tool.clone(), step, always, session_reads: None }
    }
}

/// An account with everything a decision needs, read again for every call.
#[derive(Debug, Clone)]
pub struct App {
    pub account: AccountView,
    pub known: Known,
}

impl App {
    /// A server from the older list of own MCP servers. It has no choices, so everything asks.
    pub fn custom(label: &str) -> Self {
        let account = AccountView { label: label.into(), enabled: AccountEnabled { eva: Some(true), ..AccountEnabled::default() }, ..AccountView::default() };
        Self { account, known: Known::default() }
    }

    /// Whether this call runs, asks or is off.
    pub fn decide(&self, def: &McpToolDef, arguments: &Value, project: &Path, caller: &Caller) -> Answer {
        let mut answer = self.decide_tool(&self.known.look(&self.account.service, def), arguments, project, caller);
        if answer.tool.sorted.group == Group::Reads && def.annotations.as_ref().is_some_and(|hints| hints.destructive_hint == Some(true)) {
            answer.always = false;
        }
        let terminal = matches!(caller.who, Who::Terminal { .. });
        if !caller.only_reads && answer.says == Says::Ask && (!terminal ||
            self.account.enabled.eva != Some(false) && self.account.enabled.includes("eva", None))
        {
            answer.session_reads = self.read_grant(&answer, def, arguments);
        }
        answer
    }

    /// Pin exactly what is being offered. A different tool definition, connection,
    /// access choice or set of eligible methods gives a different permission.
    fn read_grant(&self, answer: &Answer, def: &McpToolDef, arguments: &Value) -> Option<ScopedGrant> {
        use crate::sort::{plain_read, SLACK_READS};
        use sha2::{Digest, Sha256};
        let account = &self.account;
        let custom = account.id.is_empty() && account.service.is_empty() && account.native_revision.is_some();
        if (!custom && (account.id.is_empty() || account.service.is_empty())) || account.service == my_chrome::SERVICE
            || account.managed_browser || !plain_read(&account.service, def, arguments)
        {
            return None;
        }
        let reader = |tool: &KnownTool| {
            let sorted = &tool.sorted;
            tool.says_reads && sorted.group == Group::Reads && sorted.mark.is_none()
                && !sorted.unsure && !sorted.destructive && sorted.file_field.is_none()
                && self.account.access.rule(tool).0 == Rule::Ask
        };
        // A legacy custom MCP account has no file of known tools. Its loaded
        // definition and the fingerprint of that connection pin this tool alone.
        let known = if custom { &answer.tool } else { self.known.tool(&def.name)? };
        if !reader(&answer.tool) || !reader(known) || known.print != answer.tool.print {
            return None;
        }
        // Only this bounded, named family shares a grant. Individual choices
        // always stay separate. Other MCP tools get their own exact scope.
        let in_family = |name: &str| account.service == "slack" && SLACK_READS.contains(&name)
            && !account.access.tools.contains_key(name);
        let mut tools = BTreeMap::from([(&def.name, &known.print)]);
        if in_family(&def.name) {
            for other in self.known.tools.iter().filter(|other| in_family(&other.name) && reader(other)) {
                tools.insert(&other.name, &other.print);
            }
        }
        let methods = tools.keys().map(|name| match (account.service.as_str(), name.as_str()) {
            ("slack", "channels_me") => "channels".to_string(),
            ("slack", "conversations_history") => "history".to_string(),
            ("slack", "conversations_replies") => "thread replies".to_string(),
            _ => crate::known::in_words(name),
        }).collect::<Vec<_>>().join(", ");
        let place = if account.service_label.is_empty() {
            account.label.clone()
        } else if account.label.is_empty() || account.label.eq_ignore_ascii_case(&account.service_label) {
            account.service_label.clone()
        } else {
            format!("{} · {}", account.service_label, account.label)
        };
        let label = eva_approvals::visible_name(&format!("reads from {place} ({methods})"));
        let identity = serde_json::json!([account.id, account.service, account.native_revision, account.access, tools]);
        let key = format!("{:x}", Sha256::digest(identity.to_string().as_bytes()));
        ScopedGrant::plugin_reads(key, label, &answer.step)
    }

    /// The same where only the name of the tool is known. What Eva last saw of it counts.
    pub fn decide_named(&self, name: &str, arguments: &Value, project: &Path, caller: &Caller) -> Answer {
        self.decide_tool(&self.known.named(&self.account.service, name), arguments, project, caller)
    }

    fn decide_tool(&self, tool: &KnownTool, arguments: &Value, project: &Path, caller: &Caller) -> Answer {
        let chrome = self.account.service == my_chrome::SERVICE;
        let step = step(tool, chrome, arguments, project);
        let off = |why: String| Answer { says: Says::Off, chosen: false, why, tool: tool.clone(), step: step.clone(), always: false, session_reads: None };
        if let Some(why) = self.closed_to(&caller.who) {
            return off(why);
        }
        if let Some(why) = step.refused() {
            return off(why.into());
        }
        let mode = caller.who.mode();
        if chrome {
            return match mode {
                Some(mode) if !caller.only_reads => Answer::by_mode(mode, tool, step, false),
                _ => off(my_chrome::EVA_ONLY.into()),
            };
        }
        let (label, title) = (&self.account.label, tool.title());
        let writes = tool.sorted.writes_file(arguments);
        let mut rule = self.account.access.rule(tool).0;
        // The choice for "Reads" does not cover a call that writes a file.
        if writes && !self.account.access.tools.contains_key(&tool.name) && rule == Rule::Allow {
            rule = self.account.access.changes;
        }
        if rule == Rule::Off {
            return off(format!("\"{title}\" is off for {label}. The person can change that in Plugins or with `eva plugins`, at {label}."));
        }
        if caller.only_reads && (tool.sorted.group != Group::Reads || writes) {
            return off(format!("\"{title}\" of {label} can change something, and only reading is allowed here."));
        }
        if rule == Rule::Allow {
            return Answer { says: Says::Allow, chosen: true, why: String::new(), tool: tool.clone(), step, always: false, session_reads: None };
        }
        match (mode, caller.who) {
            // The choice is kept with the account, and an older own server has none.
            (Some(mode), _) => Answer::by_mode(mode, tool, step, tool.sorted.group != Group::Danger && !self.account.id.is_empty()),
            (None, Who::Routine { .. }) => {
                off(format!("\"{title}\" of {label} asks first, and nobody is here to answer. The person can set it to Allow in Plugins, at {label}."))
            }
            (None, _) => {
                off(format!("\"{title}\" of {label} asks first, and Eva cannot ask anybody here. The person can set it to Allow in Eva under Plugins, or with `eva plugins allow`, at {label}."))
            }
        }
    }

    /// Why this caller may not use the app at all.
    fn closed_to(&self, who: &Who) -> Option<String> {
        let AccountView { label, enabled, .. } = &self.account;
        let nobody = || Some(format!("Nobody may use {label} yet. The person can change that in Plugins or with `eva plugins`."));
        let not_this = || Some(format!("This agent may not use {label}. The person can change that in Plugins or with `eva plugins`."));
        match who {
            _ if enabled.paused => Some(format!("{label} is off. The person can turn it on in Plugins.")),
            Who::Agent { .. } if enabled.eva == Some(false) => nobody(),
            Who::Agent { id, chat, .. } if !enabled.includes(id, *chat) => not_this(),
            Who::Routine { agent } if !enabled.includes(agent, None) => not_this(),
            Who::Outside if !self.account.open_to_programs() => nobody(),
            _ => None,
        }
    }

    /// Whether an agent hears of this tool at all.
    pub fn shows(&self, def: &McpToolDef) -> bool {
        self.account.access.rule(&self.known.look(&self.account.service, def)).0 != Rule::Off
    }

    /// Whether this tool runs without a question for whoever may use the app.
    pub fn allows(&self, def: &McpToolDef) -> bool {
        self.account.access.rule(&self.known.look(&self.account.service, def)).0 == Rule::Allow
    }
}

impl AccountView {
    /// Whether a program outside Eva may see this account. One that nobody may use, that belongs
    /// to some agents, or My Chrome, where Eva asks before every step, stays closed.
    pub fn open_to_programs(&self) -> bool {
        self.enabled.open_to_all() && self.enabled.eva.unwrap_or(true) && !self.enabled.native_only
            && self.service != my_chrome::SERVICE
    }
}

impl AccountRecord {
    /// Write the older lists again from the choices, so that an older Eva and the helpers of other
    /// programs never see more than what runs without a question.
    pub(crate) fn mirror(&mut self, known: &Known) {
        let own = self.access.tools.iter().filter(|(name, own)| matches!(own, Own::Allow | Own::Before) && known.tool(name).is_none()).map(|(name, _)| name.clone());
        let listed = known.tools.iter().filter(|tool| self.access.rule(tool).0 == Rule::Allow).map(|tool| tool.name.clone());
        let mut allowed: Vec<String> = own.chain(listed).collect();
        allowed.sort_unstable();
        allowed.dedup();
        self.allowed_tools = allowed;
        self.keep_shared_tools();
    }
}

/// The step as the modes judge it: what the tool does, and what this call names.
fn step(tool: &KnownTool, chrome: bool, arguments: &Value, project: &Path) -> Step {
    let Sorted { group, mark, unsure, destructive, .. } = tool.sorted;
    if chrome {
        return judge_plugin(eva_approvals::plugin_reason(&tool.name).into_iter().chain([reason::OWN_CHROME]), arguments, project);
    }
    let mut about = Vec::new();
    match (group, mark) {
        (Group::Danger, Some(Mark::Deletes)) => about.push(reason::PLUGIN_DELETES),
        (Group::Danger, Some(Mark::Runs)) => about.push(reason::PLUGIN_RUNS),
        (Group::Danger, _) => about.push(reason::PLUGIN_ACTS),
        (_, Some(_)) => about.push(reason::PLUGIN_COMMENT),
        _ => {}
    }
    if unsure {
        about.push(reason::PLUGIN_UNSURE);
    }
    if destructive && group == Group::Changes {
        about.push(reason::PLUGIN_DESTRUCTIVE);
    }
    if tool.fresh() {
        about.push(reason::PLUGIN_NEW);
    }
    if about.is_empty() {
        about.push(if group == Group::Reads && !tool.sorted.writes_file(arguments) { reason::PLUGIN_READS } else { reason::PLUGIN_CHANGES });
    }
    judge_plugin(about, arguments, project)
}

#[cfg(test)]
mod tests;

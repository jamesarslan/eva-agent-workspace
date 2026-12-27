//! Approval policies and callbacks for tools that change state.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Side-effect classification for a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    /// Reads files or lists directories; never requires approval.
    ReadOnly,
    /// Writes or edits files inside the workspace.
    FileWrite,
    /// Runs an external command.
    Command,
}

/// Ready-made approval policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalPolicy {
    /// Ask before any file change or command.
    AskAllChanges,
    /// Allow file writes and edits without asking, but ask before commands.
    AllowFilesAskCommands,
    /// Allow all tools without asking.
    AllowAll,
}

/// Details presented to the caller's approval callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub tool_name: String,
    pub kind: ToolKind,
    pub summary: String,
    pub arguments: Value,
}

/// Decision returned by the caller's approval callback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Run the tool.
    Allow,
    /// Refuse the tool, with an optional plain-language reason.
    Deny(Option<String>),
}

/// Richer approval outcome that distinguishes an explicit refusal, a rule refusal, and no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalOutcome {
    /// Run the tool.
    Allow,
    /// The user explicitly declined the step, with an optional plain-language reason.
    Declined(Option<String>),
    /// Nobody answered the approval request (for example, a timeout or headless run),
    /// with an optional plain-language reason.
    NoAnswer(Option<String>),
    /// Refused by a rule or policy (not by a person saying no), with an optional plain-language
    /// reason.
    RefusedByRule(Option<String>),
}

impl From<ApprovalDecision> for ApprovalOutcome {
    fn from(decision: ApprovalDecision) -> Self {
        match decision {
            ApprovalDecision::Allow => Self::Allow,
            ApprovalDecision::Deny(reason) => Self::Declined(reason),
        }
    }
}

impl ApprovalOutcome {
    /// Collapse into the legacy [`ApprovalDecision`] enum.
    pub fn into_decision(self) -> ApprovalDecision {
        match self {
            Self::Allow => ApprovalDecision::Allow,
            Self::Declined(reason) | Self::NoAnswer(reason) | Self::RefusedByRule(reason) => {
                ApprovalDecision::Deny(reason)
            }
        }
    }
}

/// Cloneable rule deciding whether a read-only tool call must go through approval.
pub type AskedReads = Arc<dyn Fn(&ApprovalRequest) -> bool + Send + Sync>;

/// Decides whether a tool invocation is allowed to run.
pub struct ApprovalGate {
    policy: ApprovalPolicy,
    callback: Option<Box<dyn FnMut(&ApprovalRequest) -> ApprovalOutcome + Send>>,
    scope: Option<Box<dyn Fn() -> Result<(), String> + Send>>,
    never: Option<Box<dyn Fn(&ApprovalRequest) -> Option<String> + Send>>,
    asked_reads: Option<AskedReads>,
    /// What the person said with a "no", until the model hears it.
    said: Vec<String>,
}

impl ApprovalGate {
    /// Build a gate with a policy and a callback invoked whenever the policy requires asking.
    pub fn new<F>(policy: ApprovalPolicy, mut callback: F) -> Self
    where
        F: FnMut(&ApprovalRequest) -> ApprovalDecision + Send + 'static,
    {
        Self {
            policy,
            callback: Some(Box::new(move |req| ApprovalOutcome::from(callback(req)))),
            scope: None,
            never: None,
            asked_reads: None,
            said: Vec::new(),
        }
    }

    /// Build a gate with a policy and a callback that distinguishes a refusal from no answer.
    pub fn with_outcome<F>(policy: ApprovalPolicy, callback: F) -> Self
    where
        F: FnMut(&ApprovalRequest) -> ApprovalOutcome + Send + 'static,
    {
        Self {
            policy,
            callback: Some(Box::new(callback)),
            scope: None,
            never: None,
            asked_reads: None,
            said: Vec::new(),
        }
    }

    /// Build a gate that allows every tool without asking.
    pub fn allow_all() -> Self {
        Self {
            policy: ApprovalPolicy::AllowAll,
            callback: None,
            scope: None,
            never: None,
            asked_reads: None,
            said: Vec::new(),
        }
    }

    /// Revalidate a live workspace after provider or approval waits. Even a
    /// read-only tool cannot outlive the folder it was authorized to access.
    pub fn with_scope_check(mut self, check: impl Fn() -> Result<(), String> + Send + 'static) -> Self {
        self.scope = Some(Box::new(check));
        self
    }

    /// A rule for steps that no policy and no answer allows. It sees every tool call, also the ones
    /// that only read and the ones that run without asking.
    pub fn with_never(mut self, rule: impl Fn(&ApprovalRequest) -> Option<String> + Send + 'static) -> Self {
        self.never = Some(Box::new(rule));
        self
    }

    /// Which reading steps go to the callback like a change, such as reading a file with passwords.
    pub fn with_asked_reads(mut self, rule: Option<fn(&ApprovalRequest) -> bool>) -> Self {
        self.asked_reads = rule.map(|rule| Arc::new(rule) as AskedReads);
        self
    }

    /// Like [`Self::with_asked_reads`], for a rule that carries context such as a project folder.
    pub fn with_asked_reads_fn(
        mut self,
        rule: impl Fn(&ApprovalRequest) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.asked_reads = Some(Arc::new(rule) as AskedReads);
        self
    }

    /// Like [`Self::with_asked_reads`], reusing a shared rule such as from [`Self::asked_reads`].
    pub fn with_asked_reads_shared(mut self, rule: Option<AskedReads>) -> Self {
        self.asked_reads = rule;
        self
    }

    /// The rule of [`Self::with_asked_reads`], for a gate around this one.
    pub fn asked_reads(&self) -> Option<AskedReads> {
        self.asked_reads.clone()
    }

    /// The rule of [`Self::with_asked_reads`] where this gate asks at all.
    pub(crate) fn reads_to_ask(&self) -> Option<&(dyn Fn(&ApprovalRequest) -> bool + Send + Sync)> {
        self.asked_reads.as_deref().filter(|_| self.policy != ApprovalPolicy::AllowAll)
    }

    /// Whether this request goes to the callback.
    pub(crate) fn asks(&self, request: &ApprovalRequest) -> bool {
        self.needs_approval(request.kind) || request.kind == ToolKind::ReadOnly && self.reads_to_ask().is_some_and(|rule| rule(request))
    }

    /// Why this step is refused whatever the policy says.
    pub(crate) fn never(&self, request: &ApprovalRequest) -> Option<String> {
        self.never.as_ref().and_then(|rule| rule(request))
    }

    pub(crate) fn check_scope(&self) -> Result<(), crate::HarnessError> {
        if let Some(check) = self.scope.as_ref() {
            check().map_err(crate::HarnessError::Workspace)?;
        }
        Ok(())
    }

    pub fn policy(&self) -> ApprovalPolicy {
        self.policy
    }

    /// Whether `kind` requires consulting the approval callback under this gate's policy.
    pub fn needs_approval(&self, kind: ToolKind) -> bool {
        match kind {
            ToolKind::ReadOnly => false,
            ToolKind::FileWrite => matches!(self.policy, ApprovalPolicy::AskAllChanges),
            ToolKind::Command => matches!(
                self.policy,
                ApprovalPolicy::AskAllChanges | ApprovalPolicy::AllowFilesAskCommands
            ),
        }
    }

    /// Evaluate whether `request` may proceed, returning the legacy [`ApprovalDecision`].
    pub fn check(&mut self, request: &ApprovalRequest) -> ApprovalDecision {
        self.check_outcome(request).into_decision()
    }

    /// Evaluate whether `request` may proceed, distinguishing a user refusal from no answer.
    pub fn check_outcome(&mut self, request: &ApprovalRequest) -> ApprovalOutcome {
        if !self.asks(request) {
            return ApprovalOutcome::Allow;
        }

        let outcome = match self.callback.as_mut() {
            Some(cb) => cb(request),
            None => ApprovalOutcome::NoAnswer(Some("no approval handler is configured".to_string())),
        };
        if let ApprovalOutcome::Declined(Some(why)) = &outcome {
            self.said.extend(why.strip_prefix(SAID_NO_AND).map(|words| format!("I said no to that step. {words}")));
        }
        outcome
    }

    /// The words that came with a "no" and that the model has not heard yet. They are a message of the
    /// person: in the result of a tool alone, a model took them for an attack and passed over them.
    pub(crate) fn words(&mut self) -> Vec<String> {
        std::mem::take(&mut self.said)
    }
}

/// Normalize a tool call into a comparable key by trimming whitespace and sorting object keys.
pub fn canonicalize_step_key(tool_name: &str, args: &Value) -> (String, String) {
    let mut buf = String::new();
    write_canonical_json(args, &mut buf);
    (tool_name.trim().to_string(), buf)
}

fn write_canonical_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => {
            if let Ok(encoded) = serde_json::to_string(s.trim()) {
                out.push_str(&encoded);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut sorted: BTreeMap<&str, &Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.trim(), v);
            }
            out.push('{');
            for (idx, (k, v)) in sorted.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if let Ok(encoded) = serde_json::to_string(k) {
                    out.push_str(&encoded);
                }
                out.push(':');
                write_canonical_json(v, out);
            }
            out.push('}');
        }
    }
}

/// Begins the reason of a no that came with words of the person.
pub const SAID_NO_AND: &str = "The person said no and says: ";

/// Format a plain-sentence refusal result to return to the model.
pub fn denial_message(request: &ApprovalRequest, reason: Option<&str>) -> String {
    match reason.map(str::trim).filter(|s| !s.is_empty()) {
        // The words come as a message of the person, too: see `ApprovalGate::words`.
        Some(why) if why.starts_with(SAID_NO_AND) => {
            format!("The user refused to run {} ({}). {why}\nDo not try this step again unless they want it.", request.tool_name, request.summary)
        }
        Some(why) => format!(
            "The user refused to run {} ({}): {}. Go on without it or say what you could not do.",
            request.tool_name, request.summary, why.trim_end_matches('.')
        ),
        // A reason can name the other way, so only a bare no closes all of them.
        // Without the other tool in it, a model wrote with `write_file` what a refused `cp` was to put there.
        None => format!(
            "The user refused to run {} ({}). Do not reach the same by another way or with another tool. Go on without it or say what you could not do.",
            request.tool_name, request.summary
        ),
    }
}

/// Format a plain-sentence result when nobody answered an approval request.
pub fn no_answer_message(request: &ApprovalRequest, reason: Option<&str>) -> String {
    let action = crate::phrases::tool_action_phrase(&request.tool_name, &request.arguments);
    let clean_reason = reason.and_then(|r| crate::phrases::sanitize_reason(r, &request.tool_name));
    match clean_reason {
        Some(why) => format!(
            "Nobody answered in time for {action} ({why}). Do not try it again or reach the same by another way; go on without it or say what you could not do."
        ),
        None => format!(
            "Nobody answered in time for {action}. Do not try it again or reach the same by another way; go on without it or say what you could not do."
        ),
    }
}

/// Format a result for a step whose question was still open when the turn was cut. Whoever goes on
/// later must not read this as a no.
pub fn cut_message(request: &ApprovalRequest) -> String {
    let action = crate::phrases::tool_action_phrase(&request.tool_name, &request.arguments);
    format!("The turn ended before anybody answered for {action}. It did not run, and nobody said no to it. When the work goes on, you can ask for it again.")
}

/// Format a plain-sentence result when a rule or policy refuses a step.
pub fn rule_refusal_message(request: &ApprovalRequest, reason: Option<&str>) -> String {
    let action = capitalize_first(&crate::phrases::tool_action_phrase(
        &request.tool_name,
        &request.arguments,
    ));
    let clean_reason = reason
        .and_then(|r| crate::phrases::sanitize_reason(r, &request.tool_name))
        .map(|s| s.trim_end_matches('.').trim().to_string())
        .filter(|s| !s.is_empty());
    match clean_reason {
        Some(why) => format!("{action} is not allowed here: {why}. Use another way."),
        None => format!("{action} is not allowed here. Use another way."),
    }
}

/// Format a result for a step that no mode allows. There is no other way to look for.
pub fn never_message(request: &ApprovalRequest, reason: &str) -> String {
    let action = crate::phrases::tool_action_phrase(&request.tool_name, &request.arguments);
    format!(
        "Refused {action}: {} Do not try another way. Go on without it, or tell the user what to do by hand.",
        reason.trim()
    )
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::with_capacity(s.len());
            for c in first.to_uppercase() {
                out.push(c);
            }
            out.push_str(chars.as_str());
            out
        }
        None => String::new(),
    }
}

/// Format a result for a repeated step whose earlier approval question received no answer.
pub fn repeat_no_answer_message(request: &ApprovalRequest) -> String {
    let action = crate::phrases::tool_action_phrase(&request.tool_name, &request.arguments);
    format!(
        "Nobody answered earlier in this turn for {action}. Do not try it again or reach the same by another way; go on without it or say what you could not do."
    )
}

/// Format a result for a repeated step the user already declined in this turn.
pub fn repeat_declined_message(request: &ApprovalRequest) -> String {
    let action = crate::phrases::tool_action_phrase(&request.tool_name, &request.arguments);
    format!(
        "Skipped {action}: the user already said no to this step earlier in this turn. Do not try it again or reach the same by another way; go on without it or say what you could not do."
    )
}

/// Format a result when the per-turn decline limit has been reached.
pub fn decline_limit_message(request: &ApprovalRequest, limit: usize) -> String {
    let action = crate::phrases::tool_action_phrase(&request.tool_name, &request.arguments);
    match limit {
        1 => format!(
            "Skipped {action}: not asked, because the user already said no once in this turn. Do not try it again or reach the same by another way; go on without it or say what you could not do."
        ),
        2 => format!(
            "Skipped {action}: not asked, because the user already said no twice in this turn. Do not try it again or reach the same by another way; go on without it or say what you could not do."
        ),
        n => format!(
            "Skipped {action}: not asked, because the user already said no {n} times in this turn. Do not try it again or reach the same by another way; go on without it or say what you could not do."
        ),
    }
}

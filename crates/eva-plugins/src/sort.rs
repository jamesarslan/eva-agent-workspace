//! The one sorter of app tools: it reads, it changes, or it deletes, sends or pays.
//!
//! The name decides first, the label of the app second, the description and the fields third. What
//! stays unclear counts as a change that Eva cannot judge, and asks.

use std::collections::BTreeSet;

use eva_mcp::McpToolDef;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::own_services::is_own_service;

mod words;
use words::*;

/// The three rows of an app's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Reads,
    Changes,
    /// Deletes, sends or pays.
    Danger,
}

impl Group {
    pub const ALL: [Self; 3] = [Self::Reads, Self::Changes, Self::Danger];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Reads => "Reads",
            Self::Changes => "Changes",
            Self::Danger => "Deletes, sends or pays",
        }
    }
}

/// What a tool does beyond its group. "Allow everything" still asks about these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    Deletes,
    /// Sends, publishes, pays or gives access. A comment stands under Changes with this mark.
    Sends,
    /// Runs code, a query or a command that it is given.
    Runs,
}

/// Where a tool belongs, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sorted {
    pub group: Group,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
    /// Eva could not tell what it does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
    /// The app itself calls it destructive.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
    /// One plain sentence, when the name alone does not say it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// A field that makes a reading tool write a file when it is filled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_field: Option<String>,
}

const UNCLEAR: &str = "Eva cannot tell what this does.";
const WRITES_FILE: &str = "It writes a file.";
const RUNS_GIVEN: &str = "It runs what it is given.";
const HANDS_KEY: &str = "It hands out a password, a key or a sign-in.";
const ACTION: &str = "One of its actions deletes or sends.";
const FALSE_LABEL: &str = "The app says it only reads, but it does more.";

impl Sorted {
    fn new(group: Group, mark: Option<Mark>, why: &str) -> Self {
        Self { group, mark, unsure: false, destructive: false, why: why.into(), file_field: None }
    }

    fn unsure(mut self) -> Self {
        self.unsure = true;
        if self.why.is_empty() {
            self.why = UNCLEAR.into();
        }
        self
    }

    /// Whether this call is a change although the tool reads: it fills the field that names a file.
    pub fn writes_file(&self, arguments: &Value) -> bool {
        let filled = |value: &Value| !matches!(value, Value::Null | Value::Bool(false)) && value.as_str() != Some("");
        self.file_field.as_ref().and_then(|field| arguments.get(field)).is_some_and(filled)
    }
}

/// Tools of pinned servers that the rule places wrongly.
const EXCEPTIONS: &[(&str, &[&str], Group, Option<Mark>)] = &[
    ("chrome-devtools", &["take_snapshot", "take_screenshot", "get_network_request"], Group::Reads, None),
    ("slack", &["files_download"], Group::Changes, None),
    ("notion", &["API-post-search", "API-query-data-source"], Group::Reads, None),
    ("notion", &["API-post-page"], Group::Changes, None),
    (
        "playwright",
        &[
            "browser_check", "browser_uncheck", "browser_select_option", "browser_tabs", "browser_handle_dialog", "browser_keydown",
            "browser_keyup", "browser_mouse_down", "browser_mouse_up", "browser_mouse_wheel", "browser_console_clear", "browser_network_clear",
        ],
        Group::Changes,
        None,
    ),
    ("playwright", &["browser_evaluate", "browser_run_code_unsafe"], Group::Danger, Some(Mark::Runs)),
    ("blender", &["render_thumbnail_to_path"], Group::Changes, None),
];

/// The three readers selected by the pinned Slack server's --enabled-tools.
/// That server sets both hints. An added server, action or output must never
/// inherit the exception merely by using the same name or title.
pub(crate) const SLACK_READS: &[&str] = &["channels_me", "conversations_history", "conversations_replies"];

fn slack_reader(service: &str, def: &McpToolDef, tool: &Tool) -> bool {
    service == "slack" && SLACK_READS.contains(&def.name.as_str()) && def.is_reads_only_hint()
        && tool.file_field.is_none() && !tool.has_actions
        && tool.fields.iter().all(|field| matches!(field.as_str(),
            "channel_id" | "thread_ts" | "channel_types" | "types" | "limit" | "cursor" | "sort" |
            "include_activity_messages" | "include_bot_messages" | "include_replies" | "oldest" | "latest" | "inclusive"))
        && !tool.description.split_whitespace().next().and_then(stem_verb).is_some_and(|verb| verb != Verb::Read)
}

/// Sort one tool of `service`. The label of a server that the person added by hand is only advice.
pub fn sort(service: &str, def: &McpToolDef) -> Sorted {
    let labels = def.annotations.clone().unwrap_or_default();
    let tool = Tool::read(service, def);
    let known = EXCEPTIONS.iter().find(|(id, names, ..)| *id == service && names.contains(&def.name.as_str()));
    let mut sorted = match known {
        _ if slack_reader(service, def, &tool) => Sorted::new(Group::Reads, None, ""),
        Some((_, _, group, mark)) => Sorted::new(*group, *mark, if *mark == Some(Mark::Runs) { RUNS_GIVEN } else { "" }),
        None => tool.floor(tool.group()),
    };
    sorted.destructive = labels.destructive_hint == Some(true) && sorted.group != Group::Reads;
    sorted.file_field = tool.file_field.clone().filter(|_| sorted.group == Group::Reads);
    if sorted.why.is_empty() && labels.read_only_hint == Some(true) && sorted.group != Group::Reads {
        sorted.why = FALSE_LABEL.into();
    }
    sorted
}

/// No file targets, action selectors or executable text on a repeatable read.
/// A tool title or a server's hint alone is never evidence.
pub(crate) fn plain_read(service: &str, def: &McpToolDef, arguments: &Value) -> bool {
    let tool = Tool::read(service, def);
    let pinned = slack_reader(service, def, &tool);
    if def.name.is_empty() || def.name.len() > 128 || !def.name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
        return false;
    }
    if !pinned && (!def.is_reads_only_hint() || tool.destructive == Some(true)
        || !matches!(main_verb(&tool.words), Some((_, Verb::Read)))
        || tool.words.iter().any(|word| verb(word).is_some_and(|v| v != Verb::Read))
        || tool.description.split_whitespace().next().and_then(stem_verb).is_some_and(|v| v != Verb::Read)
        || tool.has(CODE_WORDS) || tool.has_field(CODE_FIELDS)
        || tool.has_field(&["output", "file", "filename", "path", "dest", "destination", "run", "save", "execute", "url", "endpoint", "headers", "body"])
        || tool.has_field(ACTION_FIELDS) || tool.has_actions)
    {
        return false;
    }
    let Some(input) = arguments.as_object() else { return false };
    let schema = &def.input_schema;
    if schema["type"] != "object" || tool.file_field.is_some() || !schema["properties"].is_object() {
        return false;
    }
    input.iter().all(|(name, value)| {
        schema["properties"].get(name).is_some() && !value.is_object()
            && !split(name).iter().any(|word| !pinned && verb(word).is_some_and(|v| v != Verb::Read)
                || matches!(word.as_str(), "password" | "secret" | "token" | "credential" | "key" | "cookie" | "authorization" | "webhook" | "post"))
            && !value.as_array().is_some_and(|values| values.iter().any(|v| v.is_object() || v.is_array()))
    })
}

/// Whether a tool surely only reads: Eva sorts it so, and the app says the same. This is the bar
/// where a program outside Eva may only look.
pub fn surely_reads(service: &str, def: &McpToolDef) -> bool {
    let sorted = sort(service, def);
    let destroys = def.annotations.as_ref().is_some_and(|a| a.destructive_hint == Some(true));
    sorted.group == Group::Reads && !sorted.unsure && sorted.file_field.is_none() && !destroys && def.is_reads_only_hint()
}

struct Tool {
    name: String,
    /// The words of the name, without the service's own.
    words: Vec<String>,
    description: String,
    reads_only: Option<bool>,
    destructive: Option<bool>,
    /// The label counts: the service is one of Eva's catalogue.
    trusted: bool,
    fields: Vec<String>,
    /// The worst thing one of its actions does.
    action: Option<Verb>,
    /// It has a list of actions.
    has_actions: bool,
    needs_file: bool,
    file_field: Option<String>,
}

impl Tool {
    fn read(service: &str, def: &McpToolDef) -> Self {
        let own: BTreeSet<String> = split(service).into_iter().collect();
        let mut words = split(&def.name);
        while words.len() > 1 && verb(&words[0]).is_none() && (own.contains(&words[0]) || FILLER.contains(&words[0].as_str())) {
            words.remove(0);
        }
        let none = serde_json::Map::new();
        let properties = def.input_schema["properties"].as_object().unwrap_or(&none);
        let required = |name: &str| def.input_schema["required"].as_array().is_some_and(|list| list.iter().any(|item| item == name));
        let actions: Vec<String> = properties.iter().filter(|(name, _)| ACTION_FIELDS.contains(&name.to_ascii_lowercase().as_str())).flat_map(|(_, field)| values(field)).collect();
        let http = actions.iter().any(|value| matches!(value.as_str(), "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"));
        let actions = if http { Vec::new() } else { actions };
        let mut files = properties.iter().filter(|(name, field)| names_output(name, field)).map(|(name, _)| name.clone()).collect::<Vec<_>>();
        let needs_file = files.iter().any(|name| required(name));
        files.truncate(1);
        let labels = def.annotations.clone().unwrap_or_default();
        Self {
            name: def.name.clone(),
            words,
            description: def.description.as_deref().unwrap_or_default().trim().to_lowercase(),
            reads_only: labels.read_only_hint,
            destructive: labels.destructive_hint,
            trusted: !service.is_empty() && !is_own_service(service),
            fields: properties.keys().map(|name| split(name).join("_")).collect(),
            action: actions.iter().filter_map(|value| main_verb(&split(value)).map(|(_, verb)| verb)).max(),
            has_actions: !actions.is_empty(),
            needs_file,
            file_field: files.pop(),
        }
    }

    fn has(&self, list: &[&str]) -> bool {
        self.words.iter().any(|word| list.contains(&word.as_str()))
    }

    fn has_field(&self, list: &[&str]) -> bool {
        self.fields.iter().any(|field| list.contains(&field.as_str()))
    }

    fn first(&self) -> &str {
        self.words.first().map_or("", String::as_str)
    }

    fn last(&self) -> &str {
        self.words.last().map_or("", String::as_str)
    }

    fn group(&self) -> Sorted {
        let main = main_verb(&self.words);
        let later = |at: usize| self.words[at + 1..].iter().find_map(|word| verb(word).filter(|found| !matches!(found, Verb::Read | Verb::Run)));
        let verb = match main {
            Some((at, Verb::Run)) => {
                if self.has(CODE_WORDS) || self.has_field(CODE_FIELDS) {
                    let runs = Sorted::new(Group::Danger, Some(Mark::Runs), RUNS_GIVEN);
                    return if self.reads_only == Some(true) { runs.unsure() } else { runs };
                }
                later(at)
            }
            Some((_, verb)) => Some(verb),
            None => None,
        };
        match verb {
            Some(Verb::Read) => self.reading(main.map_or(0, |(at, _)| at)),
            Some(Verb::Delete) => danger(Mark::Deletes, ""),
            Some(Verb::Send) => danger(Mark::Sends, ""),
            _ if self.has(&["sql", "migration"]) => danger(Mark::Runs, RUNS_GIVEN),
            Some(Verb::Change) => self.changing(),
            Some(Verb::Run) | None => self.without_verb(),
        }
    }

    fn reading(&self, at: usize) -> Sorted {
        let mut about = self.words.clone();
        about.remove(at);
        if hands_out_key(&about) {
            return danger(Mark::Sends, HANDS_KEY);
        }
        if let Some(found) = self.by_action() {
            return found;
        }
        if self.reads_only != Some(true) && (self.has(&["graphql"]) || self.has_field(QUERY_FIELDS)) {
            return danger(Mark::Runs, RUNS_GIVEN).unsure();
        }
        if self.writes_file() {
            return Sorted::new(Group::Changes, None, WRITES_FILE);
        }
        if self.reads_only == Some(false) || self.destructive == Some(true) {
            return Sorted::new(Group::Changes, None, "The app does not say that it only reads.").unsure();
        }
        Sorted::new(Group::Reads, None, "")
    }

    fn changing(&self) -> Sorted {
        let draft = self.first() == "draft" || self.last() == "draft";
        if !draft {
            if let Some(found) = self.by_nouns() {
                return found;
            }
        }
        if self.words.windows(2).any(|pair| is_key(pair)) || self.has(&["public"]) {
            return danger(Mark::Sends, "It gives access or makes something public.");
        }
        match self.adds_in_description() {
            Some("comment" | "comments") => return comment(),
            Some(_) => return danger(Mark::Sends, ""),
            None => {}
        }
        match self.by_action() {
            Some(found) if found.group == Group::Danger => return found,
            _ => {}
        }
        if ["permanent", "irreversibl", "cannot be undone", "can't be undone"].iter().any(|text| self.description.contains(text)) {
            return danger(Mark::Deletes, "The app says it cannot be undone.");
        }
        if WIDE.contains(&self.first()) {
            let told = split(&self.description).iter().filter_map(|word| stem_verb(word)).filter(|verb| *verb >= Verb::Send).max();
            if let Some(verb) = told {
                return danger(if verb == Verb::Delete { Mark::Deletes } else { Mark::Sends }, "Its description speaks of deleting, sending or paying.");
            }
        }
        let change = Sorted::new(Group::Changes, None, "");
        let wide = self.last() == "write" || ["manage", "handle", "process", "perform"].contains(&self.first());
        if wide && !self.has_actions { change.unsure() } else { change }
    }

    fn without_verb(&self) -> Sorted {
        if NOUN_VERBS.contains(&self.first()) {
            return if self.first() == "comment" || self.last().starts_with("comment") { comment() } else { danger(Mark::Sends, "") };
        }
        if let Some(found) = self.by_action() {
            return found;
        }
        // "Call this first" speaks to the model and says nothing about the tool.
        let told = Some(self.description.as_str()).filter(|text| !text.starts_with("call this ")).and_then(|text| text.split_whitespace().next());
        let told = told.and_then(|word| stem_verb(word.trim_matches(|c: char| !c.is_alphanumeric())));
        match (self.reads_only, self.destructive) {
            (Some(true), Some(true)) => return danger(Mark::Deletes, UNCLEAR).unsure(),
            (Some(true), _) => {
                return match told {
                    _ if self.writes_file() => Sorted::new(Group::Changes, None, WRITES_FILE),
                    Some(Verb::Delete) => danger(Mark::Deletes, ""),
                    Some(Verb::Send) => danger(Mark::Sends, ""),
                    Some(Verb::Change) => Sorted::new(Group::Changes, None, ""),
                    Some(Verb::Run) => Sorted::new(Group::Changes, None, "").unsure(),
                    _ if self.trusted => Sorted::new(Group::Reads, None, "The app says it only reads."),
                    _ => Sorted::new(Group::Changes, None, "The app says it only reads. Its name does not.").unsure(),
                };
            }
            _ => {}
        }
        if let Some(found) = self.by_nouns() {
            return found;
        }
        match told {
            Some(Verb::Delete) => danger(Mark::Deletes, ""),
            Some(Verb::Send) => danger(Mark::Sends, ""),
            Some(Verb::Change) => Sorted::new(Group::Changes, None, ""),
            _ if self.destructive == Some(true) => danger(Mark::Deletes, "The app calls it destructive.").unsure(),
            _ => Sorted::new(Group::Changes, None, "").unsure(),
        }
    }

    fn writes_file(&self) -> bool {
        let named = |pair: &[String]| matches!((pair[0].as_str(), pair[1].as_str()), ("to", "path" | "file") | ("as", "file"));
        self.needs_file || self.words.windows(2).any(named)
    }

    fn by_action(&self) -> Option<Sorted> {
        match self.action? {
            Verb::Delete => Some(danger(Mark::Deletes, ACTION)),
            Verb::Send => Some(danger(Mark::Sends, ACTION)),
            Verb::Run => Some(danger(Mark::Runs, RUNS_GIVEN)),
            Verb::Change => Some(Sorted::new(Group::Changes, None, "")),
            Verb::Read => None,
        }
    }

    /// A payment, a message, access: things that make a change more than a change.
    fn by_nouns(&self) -> Option<Sorted> {
        if self.has(MONEY) {
            return Some(danger(Mark::Sends, "It is about money."));
        }
        let mut comments = false;
        for (at, word) in self.words.iter().enumerate().filter(|(_, word)| REACH.contains(&word.as_str())) {
            let next = self.words.get(at + 1);
            if next.is_none_or(|next| BEFORE.contains(&next.as_str())) {
                if !word.starts_with("comment") {
                    return Some(danger(Mark::Sends, ""));
                }
                comments = true;
            }
        }
        comments.then(comment)
    }

    /// "Add a comment to an issue": what the description says it adds.
    fn adds_in_description(&self) -> Option<&str> {
        let mut words = self.description.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
        matches!(words.next()?, "add" | "adds" | "create" | "creates" | "leave" | "leaves" | "write" | "writes").then_some(())?;
        words.take(3).find(|word| matches!(*word, "comment" | "comments" | "message" | "messages" | "reply" | "replies"))
    }

    /// Nothing that asked by its name before asks less now, except what reads.
    fn floor(&self, sorted: Sorted) -> Sorted {
        if sorted.group != Group::Changes {
            return sorted;
        }
        let rest = split(&self.name).into_iter().filter(|word| !word.starts_with("comment")).collect::<Vec<_>>().join("_");
        if eva_approvals::plugin_tool_deletes(&rest) {
            danger(Mark::Deletes, &sorted.why)
        } else if eva_approvals::plugin_tool_acts(&rest) {
            danger(Mark::Sends, &sorted.why)
        } else if eva_approvals::plugin_tool_acts(&self.name) {
            Sorted { mark: Some(Mark::Sends), ..sorted }
        } else {
            sorted
        }
    }
}

fn danger(mark: Mark, why: &str) -> Sorted {
    Sorted::new(Group::Danger, Some(mark), why)
}

/// Others see it, so "Allow everything" still asks.
fn comment() -> Sorted {
    Sorted::new(Group::Changes, Some(Mark::Sends), "")
}

/// The values a field allows.
fn values(field: &Value) -> Vec<String> {
    let texts = |list: &Value| list.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
    let mut found = texts(&field["enum"]);
    for part in field["anyOf"].as_array().into_iter().chain(field["oneOf"].as_array()).flatten() {
        found.extend(texts(&part["enum"]));
        found.extend(part["const"].as_str().map(str::to_string));
    }
    found
}

/// Whether this field names a file that the tool writes.
fn names_output(name: &str, field: &Value) -> bool {
    let name = split(name).join("_");
    let told = field["description"].as_str().unwrap_or_default().to_lowercase();
    if matches!(name.as_str(), "dest" | "destination") {
        return ["file", "folder", "path"].iter().any(|word| told.contains(word));
    }
    if OUTPUT_FIELDS.contains(&name.as_str()) {
        return true;
    }
    let mut words = told.split(|c: char| !c.is_alphanumeric());
    let saves = |word: &str| ["save", "saves", "saved", "write", "writes", "written", "export", "exports", "exported", "store", "stores", "stored"].contains(&word);
    let about_file = name.contains("path") || name.contains("file");
    about_file && words.any(saves) && words.any(|word| matches!(word, "to" | "as" | "in"))
}

#[cfg(test)]
mod tests;

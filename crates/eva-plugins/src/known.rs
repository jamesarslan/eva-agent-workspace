//! The tools an app had when Eva last asked it, in `plugin-tools.json` beside the accounts.
//!
//! It is only a copy that can be read again, so a check never touches what a person chose. It
//! remembers which tools the person has seen: a new or changed one asks until then.

use std::collections::BTreeMap;

use eva_mcp::McpToolDef;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::access::{Access, App, Own, Rule};
use crate::catalog::clean_text;
use crate::sort::{sort, Group, Sorted};
use crate::store::{now_utc, validate_tool_name, AccountRecord, AccountView, PluginStore, TestedInfo};
use crate::vault::Vault;
use crate::Error;

/// File in the data folder with the last seen tools of each account.
pub const TOOLS_FILE: &str = "plugin-tools.json";
const MAX_FILE: u64 = 16 << 20;
const MAX_TOOLS: usize = 2000;

/// One tool as it was last listed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownTool {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    title: String,
    /// The first paragraph of its description.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(flatten)]
    pub sorted: Sorted,
    /// The app says that it only reads.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub says_reads: bool,
    /// Stands for its fields, labels and description.
    pub print: String,
    /// The same of the version that the person saw. Empty for a tool they have not seen.
    #[serde(default)]
    seen: String,
}

impl KnownTool {
    fn new(service: &str, def: &McpToolDef) -> Self {
        let sorted = sort(service, def);
        let title = def.title.as_deref().or(def.annotations.as_ref().and_then(|a| a.title.as_deref())).unwrap_or_default();
        Self {
            title: clean_text(title, 120),
            summary: in_short(def.description.as_deref().unwrap_or_default()),
            says_reads: def.is_reads_only_hint(),
            print: print(def, &sorted),
            seen: String::new(),
            name: def.name.clone(),
            sorted,
        }
    }

    /// The name for a person: the title the app gives, or the tool's own name in words.
    pub fn title(&self) -> String {
        if self.title.is_empty() { in_words(&self.name) } else { self.title.clone() }
    }

    /// New or changed since the person looked.
    pub fn fresh(&self) -> bool {
        self.seen != self.print
    }

    /// Seen once, but not as it is now.
    pub fn changed(&self) -> bool {
        self.fresh() && !self.seen.is_empty()
    }
}

/// What is known about the tools of one account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Known {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested: Option<TestedInfo>,
    /// When the list was read. Empty before the first time.
    #[serde(default)]
    pub listed: String,
    #[serde(default)]
    pub tools: Vec<KnownTool>,
}

impl Known {
    pub fn tool(&self, name: &str) -> Option<&KnownTool> {
        self.tools.iter().find(|tool| tool.name == name)
    }

    /// The person has looked at these tools.
    pub(crate) fn see(&mut self, which: impl Fn(&KnownTool) -> bool) {
        for tool in self.tools.iter_mut().filter(|tool| which(tool)) {
            tool.seen.clone_from(&tool.print);
        }
    }

    /// Where a tool belongs. One that was never listed is sorted by its name.
    pub fn group_of(&self, service: &str, name: &str) -> Group {
        self.tool(name).map_or_else(|| named(service, name).sorted.group, |tool| tool.sorted.group)
    }

    /// What was last seen of a tool, or what its name alone says.
    pub(crate) fn named(&self, service: &str, name: &str) -> KnownTool {
        self.tool(name).cloned().unwrap_or_else(|| {
            let bare = named(service, name);
            KnownTool { seen: if self.listed.is_empty() { bare.print.clone() } else { String::new() }, ..bare }
        })
    }

    /// The tools to show for an account: the last list, or the names that were chosen before one
    /// was read.
    pub fn shown(&self, service: &str, access: &Access) -> Vec<KnownTool> {
        if !self.listed.is_empty() {
            return self.tools.clone();
        }
        access.tools.keys().map(|name| KnownTool { seen: String::new(), print: String::new(), ..named(service, name) }).collect()
    }

    /// The tool as the app offers it now, with what the person saw of it. Before the first list
    /// there is nothing to compare with.
    pub fn look(&self, service: &str, def: &McpToolDef) -> KnownTool {
        let mut now = KnownTool::new(service, def);
        now.seen = match self.tool(&now.name) {
            _ if self.listed.is_empty() => now.print.clone(),
            Some(before) => before.seen.clone(),
            None => String::new(),
        };
        now
    }
}

/// A tool of which only the name is known.
fn named(service: &str, name: &str) -> KnownTool {
    let bare = McpToolDef { name: name.into(), title: None, description: None, input_schema: json!({}), annotations: None };
    KnownTool::new(service, &bare)
}

/// A name such as `getIssue_comments` as a person would write it.
pub fn in_words(name: &str) -> String {
    let mut words = String::new();
    let mut before = ' ';
    for c in name.chars() {
        match c {
            '_' | '-' | '.' | ' ' => words.push(' '),
            _ if c.is_uppercase() && before.is_lowercase() => words.extend([' ', c]),
            _ => words.push(c),
        }
        before = c;
    }
    let words = words.split_whitespace().enumerate().map(|(n, word)| {
        let shout = word.chars().count() > 1 && word.chars().all(|c| !c.is_lowercase());
        let mut letters = word.chars();
        match letters.next() {
            Some(first) if n == 0 => first.to_uppercase().collect::<String>() + letters.as_str(),
            _ if shout => word.to_string(),
            _ => word.to_lowercase(),
        }
    });
    let words = words.collect::<Vec<_>>().join(" ");
    if words.is_empty() { name.to_string() } else { words }
}

/// The first paragraph. Many servers write whole manuals for the model here.
fn in_short(description: &str) -> String {
    let first = description.trim().split("\n\n").next().unwrap_or_default();
    let line = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 240 {
        return line;
    }
    let cut: String = line.chars().take(239).collect();
    format!("{}…", cut.trim_end())
}

/// Another text alone does not make a tool that surely reads a new one: such texts change often.
fn print(def: &McpToolDef, sorted: &Sorted) -> String {
    let told = (sorted.group != Group::Reads).then(|| def.description.as_deref().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" "));
    let mut fields = def.input_schema.clone();
    if told.is_none() {
        without_texts(&mut fields);
    }
    let labels = def.annotations.as_ref().map(|a| (a.read_only_hint, a.destructive_hint));
    let all = json!([def.name, fields, labels.unwrap_or_default(), told, sorted.group]);
    let digest = Sha256::digest(all.to_string().as_bytes());
    digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect()
}

fn without_texts(schema: &mut Value) {
    match schema {
        Value::Object(map) => {
            map.retain(|key, value| key != "description" || !value.is_string());
            map.values_mut().for_each(without_texts);
        }
        Value::Array(items) => items.iter_mut().for_each(without_texts),
        _ => {}
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    version: u32,
    accounts: BTreeMap<String, Known>,
}

/// A change to what an account may do. What is not named stays.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AccessChange {
    pub groups: BTreeMap<Group, Rule>,
    /// `null` lets a tool follow its group again.
    pub tools: BTreeMap<String, Option<Rule>>,
    /// Tools the person has looked at, each with the version they saw.
    pub seen: BTreeMap<String, String>,
}

impl<V: Vault> PluginStore<V> {
    fn load_known(&self) -> BTreeMap<String, Known> {
        let path = self.data_dir().join(TOOLS_FILE);
        if std::fs::metadata(&path).map_or(0, |file| file.len()) > MAX_FILE {
            return BTreeMap::new();
        }
        let saved = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Saved>(&text).ok());
        saved.filter(|saved| saved.version == 1).unwrap_or_default().accounts
    }

    /// What was last seen of the tools of this account.
    pub fn known(&self, account_id: &str) -> Known {
        self.load_known().remove(account_id).unwrap_or_default()
    }

    /// Change what is known about one account. The caller holds the lock of the accounts.
    pub(crate) fn update_known(&self, account_id: &str, change: impl FnOnce(&mut Known)) -> Result<Known, Error> {
        let mut accounts = self.load_known();
        let known = accounts.entry(account_id.to_string()).or_default();
        let before = known.clone();
        change(known);
        let now = known.clone();
        if now != before {
            self.write_known(accounts)?;
        }
        Ok(now)
    }

    pub(crate) fn forget_known(&self, account_id: &str) -> Result<(), Error> {
        let mut accounts = self.load_known();
        accounts.remove(account_id).map_or(Ok(()), |_| self.write_known(accounts))
    }

    fn write_known(&self, accounts: BTreeMap<String, Known>) -> Result<(), Error> {
        let text = serde_json::to_string(&Saved { version: 1, accounts }).map_err(|_| Error::damaged())?;
        self.replace_file(TOOLS_FILE, text.as_bytes())
    }

    /// An account with what a decision needs, as it is now.
    pub fn app(&self, account_query: &str) -> Result<App, Error> {
        let account = self.find_account_any(account_query)?;
        Ok(App { known: self.known(&account.id), account })
    }

    /// Keep the list an app just gave. The first list counts as seen; a tool that comes later, or
    /// changes, asks until the person has looked at it.
    pub fn saw_tools(&self, account_id: &str, defs: &[McpToolDef]) -> Result<App, Error> {
        self.update_access(account_id, |record, known| {
            let tools = defs.iter().take(MAX_TOOLS).map(|def| known.look(&record.service, def)).collect::<Vec<_>>();
            known.tested = Some(TestedInfo { at: now_utc(), ok: true, count: tools.len() as u64, why: String::new(), refused_key: false });
            known.tools = tools;
            known.listed = now_utc();
            Ok(())
        })
    }

    /// Change the groups and single tools of an account.
    pub fn change_access(&self, account_id: &str, change: &AccessChange) -> Result<App, Error> {
        self.update_access(account_id, |record, known| {
            if record.service == crate::my_chrome::SERVICE {
                return Err(Error::validation(crate::my_chrome::EVA_ONLY));
            }
            let service = record.service.clone();
            for (group, rule) in &change.groups {
                record.access.set_group(*group, *rule);
                // The row speaks for its tools now, except for those the person set one by one.
                record.access.tools.retain(|name, own| *own != Own::Before || known.group_of(&service, name) != *group);
            }
            for (name, rule) in &change.tools {
                match rule {
                    Some(rule) => record.access.tools.insert(validate_tool_name(name)?, (*rule).into()),
                    None => record.access.tools.remove(name),
                };
            }
            known.see(|tool| change.tools.contains_key(&tool.name) || change.seen.get(&tool.name) == Some(&tool.print));
            Ok(())
        })
    }

    /// Start with the choices of a new connection.
    pub fn start_access(&self, account_id: &str, access: Access) -> Result<App, Error> {
        self.update_access(account_id, |record, _| {
            record.access = access;
            Ok(())
        })
    }

    fn update_access(&self, account_id: &str, change: impl FnOnce(&mut AccountRecord, &mut Known) -> Result<(), Error>) -> Result<App, Error> {
        let (_guard, mut store) = self.load_for_update()?;
        let record = store.accounts.get_mut(account_id).ok_or_else(Error::no_account)?;
        let before = record.clone();
        let mut done = Ok(());
        let known = self.update_known(account_id, |known| {
            done = change(record, known);
            if done.is_ok() {
                record.mirror(known);
            }
        });
        done?;
        let known = known?;
        if *record != before {
            record.updated = now_utc();
        }
        let account: AccountView = self.view_record(record, None);
        if *record != before {
            self.write_store_atomic(&store)?;
        }
        Ok(App { account, known })
    }
}

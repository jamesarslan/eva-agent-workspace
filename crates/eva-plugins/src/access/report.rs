//! What the page and the terminal show of an app: its three groups with their tools.

use serde::Serialize;

use super::{App, Own, Rule};
use crate::known::KnownTool;
use crate::my_chrome;
use crate::sort::{Group, Mark};
use crate::store::Program;

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub account_id: String,
    pub label: String,
    pub service: String,
    pub service_label: String,
    pub on: bool,
    /// When the app last gave its tools. Empty before the first time.
    pub listed: String,
    /// The server starts so that it lists only what reads.
    pub looks_only: bool,
    /// Why there is nothing to choose, for the person's own Chrome.
    pub fixed: &'static str,
    pub groups: Vec<GroupRow>,
    pub programs: Vec<ProgramRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GroupRow {
    pub id: Group,
    pub label: &'static str,
    pub rule: Rule,
    /// How many tools do not follow the row.
    pub different: usize,
    /// How many are new or changed since the person looked.
    pub fresh: usize,
    pub tools: Vec<ToolRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolRow {
    pub name: String,
    pub title: String,
    pub summary: String,
    pub rule: Rule,
    /// The person's own choice for this tool. Without one it follows its row.
    pub own: Option<Rule>,
    /// What following its row means for this tool, once the person has seen it.
    pub follows: Rule,
    /// One plain sentence about what is special, or empty.
    pub note: String,
    /// `new`, `changed` or empty.
    pub fresh: &'static str,
    /// Stands for the version shown. Sent back when the person has seen it.
    pub print: String,
}

/// One of the other programs. It gets the tools that run without a question.
#[derive(Debug, Clone, Serialize)]
pub struct ProgramRow {
    pub id: Program,
    pub label: &'static str,
    pub on: bool,
}

impl App {
    pub fn report(&self) -> Report {
        let App { account, known } = self;
        let shown = known.shown(&account.service, &account.access);
        let group = |id: Group| {
            let rule = account.access.group(id);
            let tools: Vec<ToolRow> = shown.iter().filter(|tool| tool.sorted.group == id).map(|tool| self.row(tool)).collect();
            GroupRow {
                id,
                label: id.label(),
                rule,
                different: tools.iter().filter(|tool| tool.rule != rule).count(),
                fresh: tools.iter().filter(|tool| !tool.fresh.is_empty()).count(),
                tools,
            }
        };
        let chrome = account.service == my_chrome::SERVICE;
        Report {
            account_id: account.id.clone(),
            label: account.label.clone(),
            service: account.service.clone(),
            service_label: account.service_label.clone(),
            on: !account.enabled.paused,
            listed: known.listed.clone(),
            looks_only: account.read_only && account.read_only_enforced,
            fixed: if chrome { my_chrome::EVA_ONLY } else { "" },
            groups: if chrome { Vec::new() } else { Group::ALL.map(group).into() },
            programs: if chrome { Vec::new() } else { Program::ALL.map(|id| ProgramRow { id, label: id.label(), on: account.enabled.shares_with(id) }).into() },
        }
    }

    fn row(&self, tool: &KnownTool) -> ToolRow {
        let access = &self.account.access;
        let listed = !tool.print.is_empty();
        ToolRow {
            name: tool.name.clone(),
            title: tool.title(),
            summary: tool.summary.clone(),
            // A name from before the first list has no version to compare with.
            rule: if listed { access.rule(tool).0 } else { access.tools.get(&tool.name).map_or(Rule::Ask, |own| own.rule()) },
            own: access.tools.get(&tool.name).map(|own| own.rule()),
            follows: access.follows(&tool.sorted).0,
            note: note(tool),
            fresh: match () {
                () if !listed || !tool.fresh() => "",
                () if tool.changed() => "changed",
                () => "new",
            },
            print: tool.print.clone(),
        }
    }
}

impl Own {
    fn rule(self) -> Rule {
        match self {
            Self::Allow | Self::Before => Rule::Allow,
            Self::Ask => Rule::Ask,
            Self::Off => Rule::Off,
        }
    }
}

fn note(tool: &KnownTool) -> String {
    let sorted = &tool.sorted;
    if !sorted.why.is_empty() {
        return sorted.why.clone();
    }
    match (sorted.group, sorted.mark) {
        (Group::Changes, Some(Mark::Sends)) => "Others can see what it writes.",
        (Group::Changes, _) if sorted.destructive => "The app calls it destructive.",
        _ => "",
    }
    .into()
}

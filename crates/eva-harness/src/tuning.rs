//! Parts of the loop that can be switched on and off.
//!
//! Each switch stands for one part. `eva-evals run --tuning NAME,…` turns parts on, and
//! `no_NAME` turns them off, so that the same tasks can be run with and without one of them.
//! What is on by default is in [`HarnessTuning::everywhere`] and [`HarnessTuning::in_a_folder`].

/// See the module description. The default has every switch off.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HarnessTuning {
    /// Shorten old results once, with room to spare, and remember where.
    pub steady_compaction: bool,
    /// Keep the tools after a blank reply, let a cut answer go on, and ask again for a reply that
    /// broke off.
    pub keep_going: bool,
    /// Correct harmless mistakes in the shape of arguments before anybody approves the call.
    pub repair_arguments: bool,
    /// When an edit does not match, show the closest lines or say that it is already there.
    pub edit_help: bool,
    /// Explain a tool call that was written as text instead of asking for it.
    pub explain_printed_calls: bool,
    /// Ask for a summary at the end of the running conversation, so that the server can use again
    /// what it already read. One that does not fit there is asked for in its own request.
    pub summary_in_place: bool,
    /// Tell the model where it works: system, folder, date, git, and the project's own rules.
    pub work_context: bool,
    /// Give the model the rules file of a folder when a tool first touches that folder.
    pub folder_rules: bool,
    /// Send the model's thinking back with its earlier replies while the turn runs, and take
    /// `<think>` text out of the replies of finished turns.
    pub reasoning_back: bool,
    /// Give the model `run_shell`, one line for `sh`, in place of `run_command`. Everybody else
    /// sees and approves the `run_command` call it stands for.
    pub shell_line: bool,
    /// A short prompt and short tool texts, the same for every window, and only the tools for
    /// work in a folder. The others wait behind `load_tools`.
    pub core: bool,
}

impl HarnessTuning {
    /// Every name `with` knows.
    pub const NAMES: &'static [&'static str] = &[
        "steady_compaction",
        "keep_going",
        "repair_arguments",
        "edit_help",
        "explain_printed_calls",
        "summary_in_place",
        "work_context",
        "folder_rules",
        "reasoning_back",
        "shell_line",
        "core",
    ];

    /// Names that belonged to parts that left Eva. Kept so that old settings still start.
    pub const GONE: &'static [&'static str] = &[
        "guided",
        "minimal",
        "finish_check",
        "open_failure",
        "thought_limit",
        "fresh_eyes",
        "second_look",
        "progress_stop",
        "short_output",
        "plan_in_view",
        "edit_lines",
        "structured_summary",
        "summary_low_effort",
        "plan_tool",
    ];

    /// Turn one part on, or off with a `no_` before its name. Old names are ignored.
    pub fn with(mut self, name: &str) -> Result<Self, String> {
        let (on, plain) = name.strip_prefix("no_").map_or((true, name), |rest| (false, rest));
        if Self::GONE.contains(&plain) {
            return Ok(self);
        }
        match plain {
            "steady_compaction" => self.steady_compaction = on,
            "keep_going" => self.keep_going = on,
            "repair_arguments" => self.repair_arguments = on,
            "edit_help" => self.edit_help = on,
            "explain_printed_calls" => self.explain_printed_calls = on,
            "summary_in_place" => self.summary_in_place = on,
            "work_context" => self.work_context = on,
            "folder_rules" => self.folder_rules = on,
            "reasoning_back" => self.reasoning_back = on,
            "shell_line" => self.shell_line = on,
            "core" => self.core = on,
            _ => return Err(format!("'{name}' is not known. Choose from: {}.", Self::NAMES.join(", "))),
        }
        Ok(self)
    }

    /// What a person hears about names in their settings that Eva no longer has.
    pub fn gone<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let is_gone = |name: &&str| Self::GONE.contains(&name.strip_prefix("no_").unwrap_or(name));
        let gone = names.into_iter().map(str::trim).filter(is_gone);
        gone.map(|name| format!("tuning: '{name}' is no longer part of Eva and is ignored.")).collect()
    }

    /// What every conversation with Eva Native starts from.
    pub fn everywhere() -> Self {
        Self {
            keep_going: true,
            repair_arguments: true,
            edit_help: true,
            explain_printed_calls: true,
            reasoning_back: true,
            shell_line: true,
            steady_compaction: true,
            summary_in_place: true,
            ..Self::default()
        }
    }

    /// What work in a folder starts from: `eva run`, `eva chat --local` and Work sessions.
    pub fn in_a_folder() -> Self {
        Self { core: true, work_context: true, folder_rules: true, ..Self::everywhere() }
    }

    /// Several names in one list, as a person writes them after `--tuning`.
    pub fn named<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<Self, String> {
        Self::default().with_all(names)
    }

    /// The same names on top of what is on already.
    pub fn with_all<'a>(self, names: impl IntoIterator<Item = &'a str>) -> Result<Self, String> {
        names.into_iter().try_fold(self, |tuning, name| tuning.with(name.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_name_turns_one_idea_on_and_off_again() {
        for name in HarnessTuning::NAMES {
            let on = HarnessTuning::default().with(name).unwrap();
            assert_ne!(on, HarnessTuning::default(), "{name}");
            assert_eq!(on.with(&format!("no_{name}")).unwrap(), HarnessTuning::default(), "{name}");
        }
        assert!(HarnessTuning::default().with("faster").unwrap_err().contains("shell_line"));
        let both = HarnessTuning::named(["core", " shell_line"]).unwrap();
        assert_eq!((both.core, both.shell_line, both.work_context), (true, true, false));
        assert!(HarnessTuning::named(["core", ""]).is_err());
        let less = HarnessTuning::in_a_folder().with_all(["no_core", "shell_line"]).unwrap();
        assert_eq!((less.core, less.shell_line, less.keep_going), (false, true, true));
    }

    #[test]
    fn gone_names_are_ignored_with_or_without_no_and_unknown_names_still_fail() {
        let start = HarnessTuning::in_a_folder();
        for name in HarnessTuning::GONE {
            let off = format!("no_{name}");
            assert_eq!(start.clone().with(name).unwrap(), start, "{name}");
            assert_eq!(start.clone().with(&off).unwrap(), start, "{off}");
            assert_eq!(HarnessTuning::default().with(name).unwrap(), HarnessTuning::default(), "{name}");
            assert_eq!(HarnessTuning::default().with(&off).unwrap(), HarnessTuning::default(), "{off}");
            let said = [*name, off.as_str()].map(|name| format!("tuning: '{name}' is no longer part of Eva and is ignored."));
            assert_eq!(HarnessTuning::gone([*name, off.as_str(), "core"]), said);
        }
        assert_eq!(HarnessTuning::GONE.len(), 14);
        assert!(HarnessTuning::default().with("faster").unwrap_err().contains("'faster' is not known"));
        assert!(HarnessTuning::gone(["faster", "no_shell_line"]).is_empty());
    }
}

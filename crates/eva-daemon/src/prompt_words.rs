//! The system prompt of a turn, in two forms. A larger window gets the whole one. In a small one
//! ([`eva_harness::PromptSize::Compact`]) that and all tools would leave no room to talk, so most
//! tools wait by their names there, and the words about a tool come with the tool.

use eva_harness::{SmallWindow, WaitingTools};

/// Tools for one kind of work, and what they are for in the words a person would use.
pub(crate) type Waits = (&'static [&'static str], &'static str);

pub(crate) struct Words {
    whole: String,
    small: String,
    waiting: Vec<WaitingTools>,
}

impl Words {
    pub(crate) fn new(kinds: &[Waits]) -> Self {
        let kind = |(tools, purpose): &Waits| WaitingTools {
            tools: tools.iter().map(|tool| tool.to_string()).collect(),
            purpose: purpose.to_string(),
            guide: String::new(),
        };
        Self { whole: String::new(), small: String::new(), waiting: kinds.iter().map(kind).collect() }
    }

    /// For every window. What the person wrote or saved belongs here, and every rule of safety.
    pub(crate) fn say(&mut self, text: &str) {
        self.whole.push_str(text);
        self.small.push_str(text);
    }

    /// The same in fewer words for a small window.
    pub(crate) fn say_or(&mut self, whole: &str, short: &str) {
        self.whole.push_str(whole);
        self.small.push_str(short);
    }

    /// How to use `tool`. A small window hears it while the tool, or one of its kind, is loaded.
    pub(crate) fn about(&mut self, tool: &str, text: &str) {
        self.whole.push_str(text);
        let kind = self.waiting.iter_mut().find(|kind| kind.tools.iter().any(|name| name == tool));
        debug_assert!(kind.is_some(), "{tool} waits in no kind, so nobody hears its words");
        match kind {
            Some(kind) => kind.guide = format!("{}\n{}", kind.guide, text.trim()).trim().to_string(),
            None => self.small.push_str(text),
        }
    }

    pub(crate) fn whole(&self) -> &str {
        &self.whole
    }

    /// The form for a small window, with the tools that are there from the start.
    pub(crate) fn small(&self, tools: &[&str]) -> SmallWindow {
        SmallWindow {
            system_prompt: self.small.clone(),
            tools: tools.iter().map(|tool| tool.to_string()).collect(),
            waiting: self.waiting.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_about_a_tool_wait_with_it_and_all_others_are_in_both_forms() {
        let mut words = Words::new(&[(&["set_up", "show_setup"], "routines"), (&["send_file"], "a file")]);
        words.say("Never ask for a password.");
        words.about("show_setup", "\n\nFirst look.");
        words.about("set_up", " Then prepare it.");
        words.say_or(" A long list.", " Ask for the list.");
        assert_eq!(words.whole(), "Never ask for a password.\n\nFirst look. Then prepare it. A long list.");
        let small = words.small(&["read_file"]);
        assert_eq!(small.system_prompt, "Never ask for a password. Ask for the list.");
        assert_eq!(small.waiting[0].guide, "First look.\nThen prepare it.");
        assert_eq!((small.waiting[1].guide.as_str(), small.tools.as_slice()), ("", &["read_file".to_string()][..]));
    }
}

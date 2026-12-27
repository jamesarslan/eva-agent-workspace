//! What a model is told when it calls a tool that does not exist. Nothing is run for it: the
//! model has to send the call again under the right name.

use super::teaching::text_tokens;
use crate::tool::first_line_truncated;

const COMMAND_TOOLS: &[&str] = &[
    "bash", "shell", "sh", "terminal", "exec", "execute", "executecommand", "runshell", "runshellcommand", "runterminalcmd",
];

/// Names from other agent programs, without case and punctuation, and the tool that does the job.
const KNOWN_ELSEWHERE: &[(&str, &[&str])] = &[
    ("run_command", COMMAND_TOOLS),
    ("run_shell", COMMAND_TOOLS),
    ("search_files", &["grep", "rg", "ripgrep", "search", "grepsearch", "searchfilecontent", "codebasesearch"]),
    ("read_file", &["cat", "read", "view", "openfile", "viewfile"]),
    ("list_dir", &["ls", "list", "listdirectory", "listfiles"]),
    ("write_file", &["write", "createfile"]),
    ("edit_file", &["edit", "replace", "strreplace", "searchreplace"]),
    ("update_todo", &["todo", "todowrite", "updateplan"]),
    ("ask_user", &["askuserquestion", "askquestion"]),
    ("read_skill", &["skill"]),
    ("read_page", &["webfetch", "fetch", "fetchurl"]),
    ("search_web", &["websearch", "googlesearch", "browsersearch"]),
];

/// `loadable` holds the tools that `load_tools` has to load first.
pub(super) fn unknown_tool_message(
    asked: &str,
    available: &[&str],
    loadable: &[&str],
    max_tokens: usize,
) -> String {
    let mut message = format!("Unknown tool '{}'.", first_line_truncated(asked, 60));
    if let Some(name) = right_name(asked, available) {
        message.push_str(&format!(" Use {name} instead."));
    } else if let Some(name) = right_name(asked, loadable) {
        message.push_str(&format!(
            " Use {name} instead; call load_tools with {{\"names\": [\"{name}\"]}} first."
        ));
    }
    if let Some(list) = names_that_fit(&message, available, max_tokens) {
        message.push_str(&list);
    }
    message
}

fn right_name<'a>(asked: &str, names: &[&'a str]) -> Option<&'a str> {
    let known = |asked: &str| -> Vec<&str> {
        KNOWN_ELSEWHERE.iter().filter(|(_, others)| others.contains(&asked)).map(|(name, _)| *name).collect()
    };
    let find = |wanted: &str| names.iter().copied().find(|name| plain(name) == wanted);
    // `web.search` is a name of its own. Other models put a namespace in front of the name:
    // `default_api.read_file`.
    let mut asked_plain = plain(asked);
    if known(&asked_plain).is_empty() {
        asked_plain = plain(asked.rsplit(['.', ':', '/']).next().unwrap_or(asked));
    }
    find(&asked_plain).or_else(|| known(&asked_plain).into_iter().find_map(|name| find(&plain(name))))
}

fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// As many whole names as fit after `message`, and how many are left out.
fn names_that_fit(message: &str, names: &[&str], max_tokens: usize) -> Option<String> {
    (1..=names.len()).rev().find_map(|count| {
        let more = match names.len() - count {
            0 => String::new(),
            left_out => format!(" (+{left_out} more)"),
        };
        let list = format!(" Your tools: {}{more}.", names[..count].join(", "));
        (text_tokens(message) + text_tokens(&list) <= max_tokens).then_some(list)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_a_dot_is_first_taken_whole() {
        let names = ["read_file", "search_files", "search_web"];
        for (asked, right) in [
            ("web.search", "search_web"),
            ("browser.search", "search_web"),
            ("functions.search", "search_files"),
            ("default_api.search_web", "search_web"),
            ("default_api.read_file", "read_file"),
        ] {
            assert_eq!(right_name(asked, &names), Some(right), "{asked}");
        }
        assert_eq!(right_name("web.search", &names[..2]), None);
    }
}

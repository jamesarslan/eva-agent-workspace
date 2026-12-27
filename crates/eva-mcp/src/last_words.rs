//! What the program of a plugin said before it ended: one line, short and clean enough for a person.

use crate::error::scrub_secrets;

/// The program of a local plugin ended before it answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub why: Why,
    /// The line of its log that says most, without keys and private folders.
    pub said: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The line speaks of a key that is wrong, out of date or missing.
    RefusedKey,
    /// `npx` or `uvx` did not find the package.
    NoPackage(&'static str),
    /// `npx` or `uvx` could not reach the place that has the package.
    NoNetwork(&'static str),
    Stopped,
}

impl Ended {
    /// What happened, for a person who knows the plugin by the name `app`.
    pub fn text(&self, app: &str) -> String {
        let what = match self.why {
            Why::RefusedKey => format!("{app} did not accept this key."),
            Why::NoPackage(tool) => format!("{tool} could not get the program of {app}. There is no such package."),
            Why::NoNetwork(tool) => format!("{tool} could not get the program of {app}. Check the internet connection of the computer running Eva."),
            Why::Stopped if self.said.is_some() => format!("The program of {app} stopped."),
            Why::Stopped => format!("The program of {app} stopped before it answered."),
        };
        self.said.iter().fold(what, |what, said| {
            let end = if said.ends_with(['.', '!', '?', '…']) { "" } else { "." };
            format!("{what} It said: {said}{end}")
        })
    }
}

/// What servers write when a key is wrong, out of date or missing.
const REFUSED: &[&str] = &[
    "invalid_auth", "not_authed", "invalid token", "invalid_token", "token is invalid", "invalid access token",
    "token expired", "token has expired", "token_expired", "token revoked", "token_revoked", "invalid api key", "invalid_api_key",
    "api key is invalid", "api key not valid", "api key is not valid", "incorrect api key", "api key expired", "api key has expired",
    "invalid key", "invalid credentials", "bad credentials", "unauthorized", "unauthenticated", "authentication failed",
];
const NO_PACKAGE: &[&str] = &["e404", "etarget", "404 not found", "not found in the package registry", "no matching version"];
const NO_NETWORK: &[&str] = &[
    "enotfound", "eai_again", "etimedout", "econnrefused", "econnreset", "enetunreach", "err_socket_timeout", "network",
    "failed to fetch", "dns error", "error sending request",
];
const FAILURE: &[&str] = &[
    "error", "fail", "invalid", "denied", "refused", "missing", "required", "not found", "cannot", "could not", "unable", "must ",
];
/// Only the end of a log speaks of the end of the program.
const LINES: usize = 40;
const LONGEST: usize = 200;

/// Read the log of a program that has ended. `cut`: older text was dropped, so the first line can
/// begin in the middle of a key.
pub(crate) fn ended(log: &str, cut: bool, secrets: &[String]) -> Ended {
    let text = if cut { log.split_once('\n').map_or("", |(_, rest)| rest) } else { log };
    let clean = without_colours(&hide(text, secrets));
    let lines: Vec<&str> = clean.lines().map(str::trim).filter(|line| says_something(line)).collect();
    let lines = &lines[lines.len().saturating_sub(LINES)..];
    let last = |fits: &dyn Fn(&str, &str) -> bool| lines.iter().rev().find(|line| fits(line, &line.to_lowercase())).copied();
    let has = |line: &str, words: &[&str]| words.iter().any(|word| line.contains(word));

    let (why, said) = if let Some(tool) = lines.iter().rev().find_map(|line| getting(line)) {
        let of_tool = |words: &[&str]| last(&|line, low| getting(line).is_some() && has(low, words));
        match (of_tool(NO_PACKAGE), of_tool(NO_NETWORK)) {
            (Some(line), _) => (Why::NoPackage(tool), Some(line)),
            (_, Some(line)) => (Why::NoNetwork(tool), Some(line)),
            _ => (Why::Stopped, last(&|line, _| getting(line).is_some())),
        }
    } else if let Some(line) = last(&|_, low| has(low, REFUSED) || answered_401(low)) {
        // Without a key there is nothing to refuse.
        (if secrets.is_empty() { Why::Stopped } else { Why::RefusedKey }, Some(line))
    } else {
        (Why::Stopped, last(&|_, low| has(low, FAILURE)).or(lines.last().copied()))
    };
    Ended { why, said: said.map(one_line).filter(|said| !said.is_empty()) }
}

/// Hide each value that Eva gave the program. A program can also print only a line of a longer one.
fn hide(text: &str, secrets: &[String]) -> String {
    let mut values: Vec<String> = secrets.iter().flat_map(|secret| secret.lines()).map(|line| line.trim().to_string())
        .filter(|line| line.len() >= 6).chain(secrets.iter().cloned()).collect();
    // A value can hold another one.
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    scrub_secrets(text, &values)
}

/// `npx` or `uvx`, when the line is from the tool that gets the program and not from the program.
fn getting(line: &str) -> Option<&'static str> {
    if line.starts_with("npm error") || line.starts_with("npm ERR!") {
        return Some("npx");
    }
    let low = line.to_lowercase();
    let of_uv = ["no solution found when resolving", "failed to fetch: `", "not found in the package registry", "failed to resolve `--with`"];
    of_uv.iter().any(|words| low.contains(words)).then_some("uvx")
}

/// The number alone can count anything.
fn answered_401(low: &str) -> bool {
    let words: Vec<&str> = low.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).collect();
    words.iter().enumerate().any(|(i, word)| *word == "401" && (i == 0 || matches!(words[i - 1], "http" | "status" | "code" | "error")))
}

/// Not a step of a stack trace, a bracket, or a line that a tool always writes at the end.
fn says_something(line: &str) -> bool {
    line.chars().filter(|c| c.is_alphabetic()).count() > 2
        && !["at ", "File \"", "Traceback ", "node:", "Node.js v", "npm notice", "throw ", "raise "].iter().any(|start| line.starts_with(start))
        && !line.contains("A complete log of this run")
        // `/home/user/app/index.js:10`
        && !(line.starts_with('/') && !line.contains(' '))
}

/// Terminal colours and other control characters.
fn without_colours(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next_if_eq(&'[').is_some() {
                while chars.next().is_some_and(|c| !c.is_ascii_alphabetic()) {}
            }
        } else if c == '\n' || !c.is_control() {
            out.push(c);
        } else {
            out.push(' ');
        }
    }
    out
}

/// One line without paths of the home folder, keys and the private parts of addresses.
pub fn one_line(line: &str) -> String {
    let mut out = String::new();
    let mut after_name = false;
    for word in line.split_whitespace() {
        let word = if word.contains("://") { short_address(word) } else { word.to_string() };
        let word = without_keys(&short_path(&word), after_name);
        after_name = word.to_lowercase().ends_with("bearer") || (word.ends_with([':', '=']) && names_a_key(&word));
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&word);
    }
    if out.chars().count() > LONGEST {
        out = out.chars().take(LONGEST - 1).collect::<String>().trim_end().to_string() + "…";
    }
    out
}

/// Without a name and password, and without what follows `?` or `#`.
fn short_address(word: &str) -> String {
    let (before, rest) = word.split_once("://").unwrap_or(("", word));
    let end = rest.find(['?', '#']).unwrap_or(rest.len());
    let host = rest[..end].find('/').unwrap_or(end);
    let start = rest[..host].rfind('@').map_or(0, |at| at + 1);
    let tail = rest[end..].trim_start_matches(|c| !matches!(c, '"' | '\'' | ')' | ','));
    format!("{before}://{}{tail}", &rest[start..end])
}

/// Only the last name of a path in somebody's home folder.
fn short_path(word: &str) -> String {
    let home = ["/Users/", "/home/", "/root/", ":\\Users\\", ":/Users/"].iter().filter_map(|start| word.find(start)).min();
    let Some(at) = home.filter(|_| !word.contains("://") || word.contains("file://")) else { return word.to_string() };
    let start = word[..at].rfind(|c: char| !c.is_ascii_alphanumeric()).map_or(0, |i| i + 1);
    let end = word[at..].find(['\'', '"', '`', ')', ',', ';', '>']).map_or(word.len(), |i| at + i);
    let name = word[at..end].rsplit(['/', '\\']).next().unwrap_or_default();
    format!("{}{name}{}", &word[..if word[start..].starts_with('/') { at } else { start }], &word[end..])
}

fn names_a_key(name: &str) -> bool {
    let low = name.to_lowercase();
    ["token", "key", "secret", "password", "passwd", "authorization", "bearer"].iter().any(|word| low.contains(word))
}

/// Long words of letters and digits are keys more often than words, and so is what a name of a key
/// stands before.
fn without_keys(word: &str, after_name: bool) -> String {
    let mut out = String::new();
    let part_of_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '~');
    let mut rest = word;
    while !rest.is_empty() {
        let end = rest.find(|c| !part_of_word(c)).unwrap_or(rest.len());
        let (part, more) = rest.split_at(end);
        let digit = part.contains(|c: char| c.is_ascii_digit());
        let named = after_name || out.ends_with('=') && names_a_key(&out);
        let long = part.len() >= 20 && digit && part.contains(|c: char| c.is_alphabetic());
        out.push_str(if long || (named && part.len() >= 4 && (digit || out.ends_with('='))) { "[redacted]" } else { part });
        let mark = more.chars().next().map_or(0, char::len_utf8);
        out.push_str(&more[..mark]);
        rest = &more[mark..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(log: &str) -> (Why, String) {
        let ended = ended(log, false, &["demo-value-one".into(), "line-one\nline-two-of-it".into()]);
        (ended.why, ended.said.unwrap_or_default())
    }

    #[test]
    fn the_line_that_says_why_is_found_in_the_noise() {
        let node = "Starting\n/home/user/app/index.js:10\n    throw new Error('x')\n    ^\n\nError: SLACK_TEAM_ID is required\n    at Object.<anonymous> (/home/user/app/index.js:10:7)\n    at node:internal/main:1\n\nNode.js v22.0.0\n";
        assert_eq!(read(node), (Why::Stopped, "Error: SLACK_TEAM_ID is required".into()));
        let python = "Traceback (most recent call last):\n  File \"/home/user/x.py\", line 1, in <module>\n    raise ValueError('no')\nValueError: no workspace\n";
        assert_eq!(read(python), (Why::Stopped, "ValueError: no workspace".into()));
        assert_eq!(read("\u{1b}[31mFatal: out of memory\u{1b}[0m\r\n}\n"), (Why::Stopped, "Fatal: out of memory".into()));
        assert_eq!(read("Ready\nGoodbye\n"), (Why::Stopped, "Goodbye".into()));
        assert_eq!(read("  \n}\n"), (Why::Stopped, String::new()));
    }

    #[test]
    fn a_refused_key_counts_only_in_words_about_a_key() {
        for line in ["Authentication failed - check your tokens", "Error: An API error occurred: invalid_auth", "Unauthorized", "Request failed with status code 401"] {
            assert_eq!(read(&format!("Starting\n{line}\nClosing the connection\n")), (Why::RefusedKey, line.into()));
        }
        for line in ["Loaded 401 rows and then failed", "Unknown key: count"] {
            assert_eq!(read(line).0, Why::Stopped, "{line}");
        }
    }

    #[test]
    fn a_package_that_did_not_come_is_not_a_refused_key() {
        let missing = "npm error code E404\nnpm error 404 Not Found - GET https://registry.npmjs.org/demo-none - Not found\nnpm error A complete log of this run can be found in: /home/user/.npm/_logs/x.log\n";
        assert_eq!(read(missing), (Why::NoPackage("npx"), "npm error 404 Not Found - GET https://registry.npmjs.org/demo-none - Not found".into()));
        let offline = "npm ERR! code ENOTFOUND\nnpm ERR! network request to https://registry.npmjs.org/demo failed, reason: getaddrinfo ENOTFOUND registry.npmjs.org\n";
        assert_eq!(read(offline).0, Why::NoNetwork("npx"));
        assert_eq!(read("npm error code E401\nnpm error Unable to authenticate, unauthorized\n").0, Why::Stopped);
        let uv = "  × No solution found when resolving tool dependencies:\n  ╰─▶ Because demo-none was not found in the package registry and you require demo-none, it is unsatisfiable.\n";
        assert_eq!(read(uv).0, Why::NoPackage("uvx"));
        assert_eq!(read("Error: getaddrinfo ENOTFOUND api.example.com").0, Why::Stopped, "the program itself has no network");
    }

    #[test]
    fn keys_and_private_folders_never_reach_the_person() {
        let long = "Ab3".repeat(12);
        for (line, clean) in [
            ("failed with demo-value-one here".to_string(), "failed with [redacted] here".to_string()),
            ("failed on line-two-of-it".into(), "failed on [redacted]".into()),
            (format!("error: bad token {long}"), "error: bad token [redacted]".into()),
            ("error: password=hunter for x".into(), "error: password=[redacted] for x".into()),
            ("error in Authorization: Bearer abcd1234".into(), "error in Authorization: Bearer [redacted]".into()),
            ("error: token: expired".into(), "error: token: expired".into()),
            ("failed: GET https://user:pw@example.com/a/b?token=abc&x=1".into(), "failed: GET https://example.com/a/b".into()),
            ("Cannot find module '/Users/someone/app/dist/index.js'".into(), "Cannot find module 'index.js'".into()),
            ("cannot open C:\\Users\\someone\\app\\a.txt".into(), "cannot open a.txt".into()),
            ("cannot open (/home/user/a.txt), stopped".into(), "cannot open (a.txt), stopped".into()),
        ] {
            assert_eq!(read(&line).1, clean);
        }
        let said = read(&format!("error {}", "word ".repeat(90))).1;
        assert!(said.chars().count() <= 200 && said.ends_with('…'));
    }

    #[test]
    fn a_line_that_lost_its_start_is_not_shown() {
        let ended = ended("rest-of-a-key is invalid\n", true, &[]);
        assert_eq!(ended, Ended { why: Why::Stopped, said: None });
        assert_eq!(ended.text("Slack"), "The program of Slack stopped before it answered.");
    }

    #[test]
    fn each_cause_has_its_own_sentence() {
        let text = |why| Ended { why, said: Some("invalid_auth".into()) }.text("Slack");
        assert_eq!(text(Why::RefusedKey), "Slack did not accept this key. It said: invalid_auth.");
        assert_eq!(text(Why::Stopped), "The program of Slack stopped. It said: invalid_auth.");
        assert!(text(Why::NoPackage("npx")).starts_with("npx could not get the program of Slack. There is no such package."));
        assert!(text(Why::NoNetwork("uvx")).contains("Check the internet connection"));
    }
}

//! The word lists of the sorter, and the main verb of a tool's name.

/// What a word does. A later one is worse when a tool can do several things.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Verb {
    Read,
    Change,
    Run,
    Send,
    Delete,
}

pub(super) const FILLER: &[&str] = &["api", "mcp", "batch", "bulk"];
const READS: &[&str] = &[
    "get", "list", "read", "search", "find", "fetch", "retrieve", "query", "lookup", "describe", "view", "show", "count", "inspect", "diff",
    "compare", "preview", "analyze", "explain", "summarize", "verify", "validate", "discover", "tail", "whoami", "ping", "browse", "suggest",
    "see", "peek",
];
const DELETES: &[&str] = &[
    "delete", "remove", "drop", "destroy", "purge", "trash", "erase", "wipe", "clear", "reset", "uninstall", "archive", "discard", "prune",
    "truncate", "terminate", "kill", "forget", "teardown", "destructive",
];
const SENDS: &[&str] = &[
    "send", "publish", "reply", "respond", "tweet", "forward", "broadcast", "notify", "invite", "announce", "submit", "pay", "purchase",
    "buy", "refund", "withdraw", "donate", "subscribe", "unsubscribe", "cancel", "book", "grant", "revoke", "approve", "reject", "decline",
    "accept", "sign", "login", "authorize", "deploy", "merge",
];
/// Things that count as sending only as the first word of a name without a clear verb.
pub(super) const NOUN_VERBS: &[&str] = &[
    "post", "comment", "message", "email", "mail", "order", "charge", "transfer", "share", "release", "checkout", "reserve", "call", "dm", "sms",
];
const CHANGES: &[&str] = &[
    "create", "add", "update", "edit", "set", "write", "modify", "change", "rename", "move", "copy", "clone", "duplicate", "insert", "append",
    "replace", "patch", "put", "save", "upload", "import", "attach", "assign", "unassign", "transition", "convert", "link", "unlink", "label",
    "tag", "mark", "star", "unstar", "pin", "unpin", "follow", "unfollow", "watch", "unwatch", "enable", "disable", "activate", "deactivate",
    "start", "stop", "pause", "resume", "restart", "restore", "unarchive", "untrash", "reopen", "close", "complete", "dismiss", "snooze",
    "lock", "unlock", "schedule", "register", "configure", "install", "sync", "rebase", "revert", "scale", "resize", "format", "fork", "push",
    "join", "leave", "react", "setup", "init", "provision", "draft", "navigate", "reload", "click", "type", "fill", "press", "drag", "hover",
    "scroll", "jump", "highlight", "emulate", "switch", "upgrade", "downgrade", "make", "place", "compose", "record", "mock", "route",
];
/// Verbs that are also things. They do not count when another verb follows, as in `place_search`.
const WEAK: &[&str] = &[
    "place", "make", "compose", "record", "mock", "route", "label", "tag", "link", "copy", "draft", "star", "pin", "watch", "schedule",
    "patch", "format", "lock", "register", "import", "fork", "highlight",
];
const RUNNERS: &[&str] = &["run", "execute", "exec", "eval", "evaluate", "invoke", "call", "trigger", "launch"];
pub(super) const CODE_WORDS: &[&str] = &[
    "sql", "code", "script", "shell", "command", "commands", "cmd", "python", "javascript", "js", "bash", "cypher", "luau", "osascript",
    "powershell", "graphql",
];
pub(super) const CODE_FIELDS: &[&str] =
    &["code", "sql", "script", "command", "cmd", "javascript", "python", "cypher", "statement", "cli_command", "expression", "function"];
pub(super) const QUERY_FIELDS: &[&str] =
    &["code", "sql", "script", "command", "cmd", "javascript", "python", "cypher", "statement", "cli_command"];
pub(super) const WIDE: &[&str] = &["write", "manage", "handle", "process", "perform"];
pub(super) const MONEY: &[&str] = &[
    "payment", "payments", "payout", "payouts", "refund", "refunds", "invoice", "invoices", "order", "orders", "purchase", "subscription",
    "checkout", "charge", "transfer", "money", "funds", "currency",
];
pub(super) const REACH: &[&str] = &[
    "comment", "comments", "reply", "message", "messages", "email", "mail", "post", "tweet", "permission", "permissions", "access",
    "restrictions", "visibility", "password", "passwords", "secret", "secrets", "token", "credential", "credentials", "role", "invite",
    "invitation", "invitations", "share", "sharing", "release", "deployment", "call", "sms", "public", "collaborator", "collaborators",
    "member", "members",
];
pub(super) const BEFORE: &[&str] = &["to", "on", "in", "for", "from", "by", "with"];
pub(super) const ACTION_FIELDS: &[&str] = &["action", "method", "operation", "op", "command", "mode"];
pub(super) const OUTPUT_FIELDS: &[&str] = &[
    "output_path", "output_file", "output_dir", "out_path", "out_file", "save_path", "save_to", "save_as", "dest_path", "destination_path",
    "export_path", "target_file",
];

/// The words of a name in lower case, split at signs and capitals.
pub(super) fn split(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = vec![String::new()];
    for (at, c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            words.push(String::new());
            continue;
        }
        let before = at.checked_sub(1).map(|at| chars[at]);
        let next_small = chars.get(at + 1).is_some_and(|c| c.is_lowercase());
        let starts = c.is_uppercase() && before.is_some_and(|b| b.is_lowercase() || b.is_numeric() || b.is_uppercase() && next_small);
        if starts {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.extend(c.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

pub(super) fn verb(word: &str) -> Option<Verb> {
    [(READS, Verb::Read), (DELETES, Verb::Delete), (SENDS, Verb::Send), (CHANGES, Verb::Change), (RUNNERS, Verb::Run)]
        .into_iter()
        .find(|(list, _)| list.contains(&word))
        .map(|(_, verb)| verb)
}

/// The same for a word of a sentence: "Deletes the record."
pub(super) fn stem_verb(word: &str) -> Option<Verb> {
    let word = word.to_lowercase();
    let singular = || word.strip_suffix('s').and_then(verb);
    let without_es = || word.strip_suffix("es").and_then(verb);
    let with_y = || word.strip_suffix("ies").and_then(|stem| verb(&format!("{stem}y")));
    verb(&word).or_else(singular).or_else(without_es).or_else(with_y)
}

/// The verb that says what a name does, with its place.
pub(super) fn main_verb(words: &[String]) -> Option<(usize, Verb)> {
    let verbs: Vec<(usize, Verb)> = words.iter().enumerate().filter_map(|(at, word)| Some((at, verb(word)?))).collect();
    let last = verbs.last()?.0;
    let (at, main) = *verbs.iter().find(|(at, _)| *at == last || !WEAK.contains(&words[*at].as_str()))?;
    // "draft_and_send", "find_and_replace": what follows counts when it does more.
    let joined = |(next, found): &&(usize, Verb)| {
        *next > at && matches!(words[next - 1].as_str(), "and" | "or" | "then") && (main == Verb::Read && *found != Verb::Read || *found >= Verb::Send)
    };
    if let Some(more) = verbs.iter().find(joined) {
        return Some(*more);
    }
    // "list_update" updates a list.
    let looks = matches!(words[at].as_str(), "list" | "view" | "search" | "query" | "count" | "preview");
    let end = verbs.last().filter(|(end, found)| looks && *end > at && *end + 1 == words.len() && *found != Verb::Read && !WEAK.contains(&words[*end].as_str()));
    Some(*end.unwrap_or(&(at, main)))
}

/// `api_key` and the like.
pub(super) fn is_key(pair: &[String]) -> bool {
    matches!(pair[0].as_str(), "api" | "private" | "access" | "secret") && matches!(pair[1].as_str(), "key" | "keys")
}

/// Whether what a reading tool returns is a password, a key or a sign-in.
pub(super) fn hands_out_key(about: &[String]) -> bool {
    let Some(last) = about.last() else { return false };
    let pair = about.len() > 1 && {
        let pair = &about[about.len() - 2..];
        is_key(pair) || matches!(pair[0].as_str(), "access" | "api" | "auth" | "refresh") && last == "tokens"
    };
    pair || matches!(last.as_str(), "password" | "passwords" | "secret" | "secrets" | "credential" | "credentials" | "cookie" | "cookies" | "token")
}

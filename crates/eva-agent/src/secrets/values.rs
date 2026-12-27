//! Tells a real password or key from words about one. A program that names `GEMINI_API_KEY` or
//! reads it from its surroundings holds no secret. `find` is the broad check that memory needs: it
//! counts every name next to a value. This one is for approvals and for what tools show.
use super::find::{find_secret_spans, SecretSpan};
use serde_json::Value;

/// Words in an example or a placeholder.
const EXAMPLES: &[&str] = &[
    "your", "example", "placeholder", "changeme", "change_me", "change-me", "dummy", "insert", "replace", "redacted", "xxxx", "****", "enter ",
    "...", "\u{2026}", "<", "todo",
];

/// The secrets in a text, without variable names, look-ups, types and placeholders. A program can
/// be read and edited with only these hidden.
pub fn spans(text: &str) -> Vec<SecretSpan> {
    find_secret_spans(text).into_iter().filter(|span| span.kind != "INLINE_SECRET" || is_value(text, span)).collect()
}

/// Whether what stands beside a word such as `password` can be a password.
fn is_value(text: &str, span: &SecretSpan) -> bool {
    let value = &text[span.start..span.end];
    // The mark of a bare `password=`, and rests of quotes and brackets.
    if value.ends_with(['=', ':']) || !value.chars().any(char::is_alphanumeric) || is_example(value) {
        return false;
    }
    match text[..span.start].chars().next_back().filter(|c| matches!(c, '"' | '\'')) {
        // `print('api_key:', key)`: the quote closes the text before it.
        Some(quote) => !closes_text(&text[..span.start - 1], quote) && !is_template(value),
        None => !is_code(value),
    }
}

fn is_example(value: &str) -> bool {
    let lower = value.to_lowercase();
    let name = value.contains('_') && value.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    name || EXAMPLES.iter().any(|word| lower.contains(word))
}

/// `{key}`, `${KEY}` and `%s` are filled in later.
fn is_template(value: &str) -> bool {
    value.starts_with(['$', '%', '{']) || value.contains("${") || value.contains('{') && value.contains('}')
}

/// Whether an odd number of these quotes stands before this place on its line.
fn closes_text(before: &str, quote: char) -> bool {
    let line = before.rsplit('\n').next().unwrap_or(before);
    let mut escaped = false;
    let mut open = false;
    for c in line.chars() {
        open ^= c == quote && !escaped;
        escaped = c == '\\' && !escaped;
    }
    open
}

/// Words that name a secret in a program.
const NAMES: &[&str] = &["key", "token", "secret", "password", "passwd", "credential", "auth", "value"];

/// Without quotes, part of a program is no value: a call, a look-up, a type or the name of a
/// variable. `password=correct_horse` stays one, because nothing in it names a secret.
fn is_code(value: &str) -> bool {
    let value = value.trim_end_matches([')', ']', '}', ',', ';']);
    let word = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphabetic() || c == '_');
    let lower = value.to_ascii_lowercase();
    let names = value.split('.').all(word);
    let named = lower.split(['.', '_']).any(|part| NAMES.iter().any(|name| part.trim_end_matches('s') == *name || part == *name));
    value.contains(['(', '[', '{', '$', '\\', '|'])
        || names && (value.contains('.') || named || matches!(lower.as_str(), "str" | "string" | "bytes" | "any" | "optional" | "undefined"))
}

/// Whether a text holds a value that is a password or key for sure: a known form with a real
/// length, or a long random value beside a word such as `api_key`.
pub fn holds_sure_value(text: &str) -> bool {
    spans(text).iter().any(|span| {
        let value = &text[span.start..span.end];
        match span.kind {
            "INLINE_SECRET" => is_random(value),
            "URL_SECRET" => !is_example(value) && value.chars().any(|c| c.is_ascii_digit()) && value.chars().any(char::is_alphabetic),
            kind => !is_example(value) && (kind.contains("PRIVATE") || is_random(value)),
        }
    })
}

/// Whether `is` holds for a text somewhere in the arguments of a call. What a file held before does
/// not count.
pub fn any_text(value: &Value, is: &dyn Fn(&str) -> bool) -> bool {
    match value {
        Value::String(text) => is(text),
        Value::Array(items) => items.iter().any(|item| any_text(item, is)),
        Value::Object(fields) => fields.iter().any(|(name, value)| name != "old_text" && any_text(value, is)),
        _ => false,
    }
}

/// The values of Eva's key store, the tokens of her own ChatGPT sign-ins and the keys from her
/// environment. Short ones would match by chance.
pub fn kept_values(data: &std::path::Path) -> Vec<String> {
    let text = std::fs::read_to_string(data.join("secrets.env")).unwrap_or_default();
    let values = text.lines().filter(|line| !line.trim_start().starts_with('#')).filter_map(|line| line.split_once('='));
    values.map(|(_, value)| value.trim().trim_matches(['"', '\'']).to_string()).chain(chatgpt_tokens(data)).filter(|value| value.len() >= 12).chain(eva_harness::own_key_values()).collect()
}

/// `eva-signin-openai` keeps one file for each account there.
fn chatgpt_tokens(data: &std::path::Path) -> Vec<String> {
    let files = std::fs::read_dir(data.join("chatgpt")).into_iter().flatten().flatten().map(|file| file.path());
    let records = files.filter(|path| path.extension().is_some_and(|kind| kind == "json"))
        .filter_map(|path| serde_json::from_str::<Value>(&std::fs::read_to_string(path).ok()?).ok());
    records.flat_map(|record| ["access", "renewal"].map(|name| record["tokens"][name].as_str().unwrap_or_default().to_string())).collect()
}

/// Long, with letters and digits, and not one sign over and over.
fn is_random(value: &str) -> bool {
    let mut signs: Vec<char> = value.chars().collect();
    signs.sort_unstable();
    signs.dedup();
    let sequence = ["1234567", "abcdefg", "0000000"].iter().any(|run| value.to_ascii_lowercase().contains(run));
    value.len() >= 16
        && signs.len() >= 8
        && !sequence
        && !value.contains(char::is_whitespace)
        && value.chars().any(|c| c.is_ascii_digit())
        && value.chars().any(|c| c.is_ascii_alphabetic())
}

//! Keys in a person's own words: "api key …", "the token is …", `NAME_KEY=…`.
//!
//! [`super::find_secret_spans`] knows keys by their shape and also reads what tools
//! print. A key without a known shape shows itself only by the words around it, and that is a safe
//! guess only for what a person typed. `ui/typed-keys.js` has the same rules for the message box,
//! and both are held to `eva-web/tests/fixtures/typed-keys.json`.

use super::find::SecretSpan;

const BEFORE: usize = 64;
const AFTER: usize = 44;

/// Beginnings that say enough without any word beside them, with the fewest characters after them.
const STARTS: &[(&str, usize)] = &[
    ("BSA", 28), ("tvly-", 20), ("pplx-", 32), ("gsk_", 32), ("r8_", 30), ("lin_api_", 30), ("ntn_", 30),
    ("fc-", 28), ("figd_", 30),
];

/// A space here stands for a space, "-", "_" or nothing.
#[rustfmt::skip]
const CLEAR: &[&str] = &[
    "api key", "api token", "api secret", "access key", "access token", "auth token", "secret key", "client secret",
    "private key", "bearer token", "subscription token",
    "api schlüssel", "zugangsschlüssel", "geheimschlüssel", "api nyckel", "api nøkkel", "api nøgle", "api sleutel",
    "clé api", "clé d'api", "clef api", "clave api", "clave de api", "clave de la api", "chave api", "chave de api",
    "chave da api", "chiave api", "api anahtar", "api avain", "klucz api", "api ключ", "ключ api", "api キー",
    "api 密钥", "api 키", "مفتاح api",
];
#[rustfmt::skip]
const VAGUE: &[&str] = &[
    "key", "token", "secret", "credential", "schlüssel", "nyckel", "nøkkel", "nøgle", "sleutel", "clé", "clef", "jeton",
    "clave", "chave", "chiave", "anahtar", "avain", "klucz", "ключ", "токен", "キー", "トークン", "密钥", "令牌", "키", "토큰",
    "مفتاح",
];
/// "My … key" is a credential, "the key" may be anything.
#[rustfmt::skip]
const MINE: &[&str] = &[
    "my", "our", "mein", "meine", "unser", "min", "mitt", "vår", "mijn", "mon", "ma", "mi", "mio", "mia", "meu", "minha",
    "benim", "moj", "mój", "мой", "私の", "我的",
];
/// Words that make "key" or "token" something else.
#[rustfmt::skip]
const OTHER_KEYS: &[&str] = &[
    "public", "primary", "foreign", "cache", "partition", "sort", "object", "map", "json", "lookup", "idempotency",
    "session", "translation", "query", "react", "row", "registry", "page", "csrf", "xsrf", "cancel", "cancellation",
    "design", "continuation", "cursor", "host",
];
/// A value right after one of these is named, and it is no key.
#[rustfmt::skip]
const NAMED: &[&str] = &[
    "commit", "hash", "sha", "sha1", "sha256", "md5", "id", "ids", "uuid", "guid", "session", "thread", "run", "build",
    "version", "branch", "revision", "rev", "checksum", "digest", "order", "invoice", "ticket", "issue", "file", "folder",
    "path", "bucket", "container", "image", "tag", "user", "project", "model", "pod", "device", "serial", "tracking",
    "address", "fingerprint", "ed25519", "rsa",
];

/// "My key is …" hands a value over as plainly as "my key: …".
const IS: &[&str] = &["is", "ist", "lautet", "är", "er", "es", "est", "è", "é"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shape {
    /// A word, a name, a number, a file, an address.
    Plain,
    /// Letters and digits that could still be a name with a number in it.
    Mixed,
    /// A commit, a checksum, a UUID, and the form some services give their keys.
    Hash,
    /// Nobody would call a thing that.
    Random,
}

fn joins(c: char) -> bool {
    matches!(c, '-' | '_' | '.' | '/' | '+' | '~')
}

/// How often the kind of character changes: small letter, capital, digit.
fn turns(part: &[char]) -> usize {
    let kind = |c: char| if c.is_ascii_digit() { 0 } else if c.is_ascii_uppercase() { 1 } else { 2 };
    part.windows(2).filter(|w| kind(w[0]) != kind(w[1])).count()
}

fn is_uuid(value: &[char]) -> bool {
    value.len() == 36 && value.iter().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { *c == '-' } else { c.is_ascii_hexdigit() })
}

fn shape(value: &[char]) -> Shape {
    let digits = value.iter().filter(|c| c.is_ascii_digit()).count();
    let letters = value.iter().filter(|c| c.is_ascii_alphabetic()).count();
    if letters == 0 || value.len() < 12 || value[0] == '/' || value[0] == '~' {
        return Shape::Plain;
    }
    // A path has short parts, a key that happens to contain "/" has none.
    if value.contains(&'/') && (value.len() < 32 || value.split(|c| *c == '/').any(|part| part.len() < 6 || turns(part) < 2)) {
        return Shape::Plain;
    }
    if let Some(dot) = value.iter().rposition(|c| *c == '.') {
        // A file, a site or a version.
        if value.len() - dot <= 7 {
            return Shape::Plain;
        }
    }
    let bare = if value.starts_with(&['0', 'x']) { &value[2..] } else { value };
    if is_uuid(value) || (digits > 0 && bare.len() >= 16 && bare.iter().all(char::is_ascii_hexdigit)) {
        return Shape::Hash;
    }
    let parts = value.split(|c| joins(*c));
    let mut best = Shape::Plain;
    for part in parts {
        let has_digit = part.iter().any(char::is_ascii_digit);
        if (part.len() >= 10 && has_digit && turns(part) >= 3) || (part.len() >= 20 && turns(part) >= 6) {
            return Shape::Random;
        }
        if part.len() >= 8 && has_digit && turns(part) >= 2 {
            best = Shape::Mixed;
        }
    }
    best
}

/// A value that reads like words, "demo-key-000", and is no file, address or name of a setting.
fn could_be_key(value: &[char]) -> bool {
    let any = |test: fn(&char) -> bool| value.iter().any(test);
    let setting = value.contains(&'_') && !any(char::is_ascii_lowercase);
    let file = value.iter().rposition(|c| *c == '.').is_some_and(|dot| value.len() - dot <= 7);
    value.len() >= 12 && any(char::is_ascii_alphabetic) && any(char::is_ascii_digit) && !any(|c| matches!(c, '/' | '~')) && !setting && !file
}

/// How many letters may follow a word: a plural in English, an ending elsewhere. "Tokens" are
/// what a model reads.
fn ending(phrase: &str) -> usize {
    match phrase.rsplit(' ').next().unwrap_or(phrase) {
        "token" => 0,
        "nyckel" | "anahtar" | "avain" | "schlüssel" | "sleutel" => 6,
        last if last.is_ascii() => 1,
        _ => usize::MAX,
    }
}

/// Where `phrase` starts and ends in `text`, the last one. `camel` is the same text with its capitals.
fn last(text: &[char], phrase: &str, camel: &[char]) -> Option<(usize, usize)> {
    (0..text.len()).rev().find_map(|start| {
        let mut at = start;
        for c in phrase.chars() {
            if c == ' ' {
                at += usize::from(text.get(at).is_some_and(|c| matches!(c, ' ' | '-' | '_')));
            } else if text.get(at) == Some(&c) {
                at += 1;
            } else {
                return None;
            }
        }
        let begins = start == 0 || !text[start].is_ascii() || !text[start - 1].is_ascii_alphanumeric()
            || (camel[start].is_ascii_uppercase() && camel[start - 1].is_ascii_lowercase());
        let more = text[at..].iter().take_while(|c| c.is_alphanumeric()).count();
        let allowed = ending(phrase);
        let ends = more == 0 || (more <= allowed && (allowed != 1 || text[at] == 's'));
        (begins && ends).then_some((start, if allowed == usize::MAX { at } else { at + more }))
    })
}

fn words(text: &[char]) -> Vec<String> {
    text.split(|c| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.iter().collect()).collect()
}

fn named(words: &[String]) -> bool {
    words.last().is_some_and(|word| NAMED.contains(&word.as_str()))
}

#[derive(Clone, Copy, Default)]
struct Said {
    /// The words name an API key or a token, not just "key".
    clear: bool,
    /// Nothing but a few small words stand between.
    beside: bool,
    /// The value stands right behind the words: "my key: …", "the API key is …".
    handed: bool,
}

fn judge(text: &[char], camel: &[char], before: bool) -> Option<Said> {
    let clear = CLEAR.iter().filter_map(|p| last(text, p, camel)).max_by_key(|m| m.1);
    let vague = VAGUE.iter().filter_map(|p| last(text, p, camel)).max_by_key(|m| m.1);
    // "api key" also holds "key": the clear one counts when it is the same place.
    let (start, end, clear) = match (clear, vague) {
        (Some(c), Some(v)) if v.1 > c.1 => (v.0, v.1, false),
        (Some(c), _) => (c.0, c.1, true),
        (None, Some(v)) => (v.0, v.1, false),
        (None, None) => return None,
    };
    let earlier = words(&text[..start]);
    if !clear && earlier.last().is_some_and(|word| OTHER_KEYS.contains(&word.as_str())) {
        return None;
    }
    let gap = if before { &text[end..] } else { &text[..start] };
    let between = words(gap);
    let small = between.len() <= 3 && between.iter().all(|w| w.chars().count() <= 9 && !w.chars().any(|c| c.is_ascii_digit()));
    let sign = gap.iter().find(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`'));
    let joined = start > 0 && matches!(text[start - 1], '_' | '-');
    let given = before && between.is_empty() && matches!(sign, Some('=' | ':')) && (joined || !text[start..end].starts_with(&['k', 'e', 'y']));
    let mine = earlier.iter().rev().take(4).any(|word| MINE.contains(&word.as_str())) || text[start..end].ends_with(&['ı', 'm']);
    let clear = clear || given || mine;
    let direct = match between.as_slice() {
        [] => mine || matches!(sign, Some('=' | ':')),
        [word] => IS.contains(&word.as_str()),
        _ => false,
    };
    Some(Said { clear, beside: small, handed: before && clear && direct })
}

/// The words before a value that belong to it: not those of another paragraph or sentence.
fn before(all: &[char], start: usize) -> &[char] {
    let window = &all[start.saturating_sub(BEFORE)..start];
    let cut = (1..window.len()).rev().find(|&i| {
        let ends = (window[i - 1] == '\n' && window[i] == '\n')
            || (matches!(window[i - 1], '.' | '!' | '?') && window[i].is_whitespace());
        ends && window[i..].iter().any(|c| c.is_alphanumeric())
    });
    &window[cut.unwrap_or(0)..]
}

fn after(all: &[char], end: usize) -> &[char] {
    let window = &all[end..all.len().min(end + AFTER)];
    let cut = window.iter().enumerate().position(|(i, c)| {
        matches!(c, '\n' | ',' | ';') || (matches!(c, '.' | '!' | '?') && window.get(i + 1).is_none_or(|c| c.is_whitespace()))
    });
    &window[..cut.unwrap_or(window.len())]
}

fn known(value: &[char]) -> bool {
    STARTS.iter().any(|(start, tail)| {
        let start: Vec<char> = start.chars().collect();
        value.starts_with(&start) && value.len() >= start.len() + tail && turns(&value[start.len()..]) >= 6
    })
}

fn is_key(all: &[char], start: usize, end: usize) -> bool {
    let value = &all[start..end];
    if known(value) {
        return true;
    }
    let shape = shape(value);
    if shape == Shape::Plain && !could_be_key(value) {
        return false;
    }
    let lower = |part: &[char]| part.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect::<Vec<_>>();
    let ahead = before(all, start);
    let front = lower(ahead);
    if named(&words(&front)) {
        return false;
    }
    let behind = after(all, end);
    let back = lower(behind);
    let said = [judge(&front, ahead, true), judge(&back, behind, false).map(|said| Said {
        // "… is my key", not "… changed the key".
        beside: said.beside && words(&back).first().is_some_and(|w| !w.ends_with("ed")),
        ..said
    })];
    said.into_iter().flatten().any(|said| match (shape, said.clear, said.beside) {
        (Shape::Random, true, _) => value.len() >= 12,
        (Shape::Random, false, true) => value.len() >= 16,
        (Shape::Random, false, false) => value.len() >= 20,
        (Shape::Mixed | Shape::Hash, clear, beside) => clear && beside,
        (Shape::Plain, ..) => said.handed,
    })
}

/// Keys that only the words beside them, or a well-known beginning, give away. `taken` are the
/// places something else has already dealt with.
pub fn find(text: &str, taken: &[(usize, usize)]) -> Vec<SecretSpan> {
    let at: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
    let all: Vec<char> = text.chars().collect();
    let mut found: Vec<SecretSpan> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let part = |c: char| c.is_ascii_alphanumeric() || joins(c);
        if !part(all[i]) {
            i += 1;
            continue;
        }
        let run = i + all[i..].iter().take_while(|c| part(**c)).count();
        let (mut start, mut end) = (i, run);
        while end > start && matches!(all[end - 1], '.' | '/' | '-' | '~') {
            end -= 1;
        }
        while start < end && matches!(all[start], '.' | '-' | '+') {
            start += 1;
        }
        i = run;
        // The second half of "id:secret" follows its first half.
        let second = found.last().is_some_and(|last| start > 0 && all[start - 1] == ':' && last.end == at[start - 1]);
        let free = !taken.iter().any(|&(from, to)| at[start] < to && at[end] > from);
        if start == end || !free || !(is_key(&all, start, end) || (second && shape(&all[start..end]) != Shape::Plain)) {
            continue;
        }
        end += all[end..].iter().take(2).take_while(|c| **c == '=').count();
        i = i.max(end);
        match found.last_mut() {
            Some(last) if second => last.end = at[end],
            _ => found.push(SecretSpan { start: at[start], end: at[end], kind: "API_KEY", label: "Key in the message" }),
        }
    }
    found
}

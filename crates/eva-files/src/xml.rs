//! A small reader for the XML inside documents. It never fails: what it does not understand it leaves
//! out, and names are read without their prefix, because every program chooses its own.

use std::borrow::Cow;

#[derive(Debug, PartialEq)]
pub(crate) enum Event<'a> {
    Open(Tag<'a>),
    Close(&'a str),
    Text(Cow<'a, str>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Tag<'a> {
    pub name: &'a str,
    /// The attributes as they stand in the file.
    inside: &'a str,
}

impl<'a> Tag<'a> {
    fn attributes(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        let mut rest = self.inside;
        std::iter::from_fn(move || {
            let (name, more) = rest.split_once('=')?;
            let more = more.trim_start();
            let quote = more.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            let (value, after) = more[1..].split_once(quote)?;
            rest = after;
            Some((name.trim(), value))
        })
    }

    /// The value of an attribute, whatever prefix it has.
    pub(crate) fn get(self, name: &str) -> Option<Cow<'a, str>> {
        let exact = self.attributes().find(|(key, _)| *key == name);
        exact.or_else(|| self.attributes().find(|(key, _)| local(key) == name)).map(|(_, value)| decoded(value))
    }

    /// The value of an attribute that has a prefix. `r:id` stands next to another `id`.
    pub(crate) fn prefixed(self, name: &str) -> Option<Cow<'a, str>> {
        self.attributes().find(|(key, _)| key.contains(':') && local(key) == name).map(|(_, value)| decoded(value))
    }

    pub(crate) fn number(self, name: &str) -> Option<usize> {
        self.get(name)?.trim().parse().ok()
    }
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

pub(crate) struct Reader<'a> {
    rest: &'a str,
    /// The end of a tag such as `<br/>`, which comes as an event of its own.
    close: Option<&'a str>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self { rest: text, close: None }
    }

    /// What is still to be read.
    pub(crate) fn rest(&self) -> &'a str {
        self.rest
    }

    /// Go on behind the end of `name`, whose start was just read.
    pub(crate) fn pass(&mut self, name: &str) {
        let mut depth = 1;
        while depth > 0 {
            match self.next() {
                Some(Event::Open(tag)) if tag.name == name => depth += 1,
                Some(Event::Close(end)) if end == name => depth -= 1,
                None => return,
                _ => {}
            }
        }
    }

    fn after(&mut self, end: &str) -> &'a str {
        let (inside, rest) = self.rest.split_once(end).unwrap_or((self.rest, ""));
        self.rest = rest;
        inside
    }
}

impl<'a> Iterator for Reader<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        if let Some(name) = self.close.take() {
            return Some(Event::Close(name));
        }
        loop {
            if self.rest.is_empty() {
                return None;
            }
            let Some(inside) = self.rest.strip_prefix('<') else {
                let end = self.rest.find('<').unwrap_or(self.rest.len());
                let (text, rest) = self.rest.split_at(end);
                self.rest = rest;
                return Some(Event::Text(decoded(text)));
            };
            if let Some(data) = inside.strip_prefix("![CDATA[") {
                self.rest = data;
                return Some(Event::Text(Cow::Borrowed(self.after("]]>"))));
            }
            if inside.starts_with("!--") {
                self.after("-->");
                continue;
            }
            if inside.starts_with(['?', '!']) {
                self.after(">");
                continue;
            }
            let end = tag_end(inside);
            let tag = &inside[..end];
            self.rest = inside.get(end + 1..).unwrap_or("");
            if let Some(name) = tag.strip_prefix('/') {
                return Some(Event::Close(local(name.trim())));
            }
            let (tag, empty) = tag.strip_suffix('/').map_or((tag, false), |tag| (tag, true));
            let (name, inside) = tag.split_at(tag.find(char::is_whitespace).unwrap_or(tag.len()));
            let name = local(name);
            self.close = empty.then_some(name);
            return Some(Event::Open(Tag { name, inside }));
        }
    }
}

/// Where a tag ends. A `>` between quotes belongs to a value.
fn tag_end(text: &str) -> usize {
    let mut quote = None;
    for (at, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            (None, b'>') => return at,
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if open == byte => quote = None,
            _ => {}
        }
    }
    text.len()
}

/// "&#x0010FFFF;" and the like.
const LONGEST_NAME: usize = 16;

fn decoded(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        // The longest name is short. A text full of "&" must not be looked through again and again.
        let end = rest.bytes().take(LONGEST_NAME).position(|byte| byte == b';');
        let sign = end.and_then(|end| Some((sign(&rest[1..end])?, &rest[end + 1..])));
        match sign {
            Some((sign, after)) => {
                out.push(sign);
                rest = after;
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn sign(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_texts_and_signs_are_read_without_prefixes() {
        let text = "<?xml version='1.0'?><!-- <a> --><w:p w:id=\"a>b\" id='2'>Fish &amp; chips &#x41;&#66; &no; <w:br/><![CDATA[<b>]]></w:p>";
        let mut events = Reader::new(text);
        let Some(Event::Open(tag)) = events.next() else { panic!() };
        assert_eq!((tag.name, tag.get("id").as_deref(), tag.prefixed("id").as_deref()), ("p", Some("2"), Some("a>b")));
        let rest: Vec<Event> = events.collect();
        assert_eq!(rest[0], Event::Text("Fish & chips AB &no; ".into()));
        assert!(matches!(rest[1], Event::Open(Tag { name: "br", .. })));
        assert_eq!(rest[2..], [Event::Close("br"), Event::Text("<b>".into()), Event::Close("p")]);
    }

    #[test]
    fn a_text_of_nothing_but_signs_is_read_once() {
        let text = "&".repeat(4 * 1024 * 1024);
        let start = std::time::Instant::now();
        assert_eq!(decoded(&text), text);
        assert_eq!(decoded("a &\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}; &gt;"), "a &\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}; >");
        assert!(start.elapsed() < std::time::Duration::from_secs(20), "{:?}", start.elapsed());
    }

    #[test]
    fn a_part_can_be_left_out_and_a_broken_file_ends() {
        let mut events = Reader::new("<x><x>1</x></x>2<open attr=\"never closed");
        assert!(matches!(events.next(), Some(Event::Open(Tag { name: "x", .. }))));
        events.pass("x");
        assert_eq!(events.next(), Some(Event::Text("2".into())));
        assert!(events.count() <= 2);
        for broken in ["<", "</", "<a", "&", "<![CDATA[", "<!--", "<a b=>", "<a b='"] {
            assert!(Reader::new(broken).count() <= 2, "{broken}");
        }
    }
}

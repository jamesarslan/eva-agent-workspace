//! Streaming line-by-line syntax highlighting for fenced code blocks.
//! One small general reader covers the common languages and keeps multi-line comments and strings
//! across lines without adding anything in front of the code.

use crate::line::Line;
use crate::theme::Role;
use crate::Paint;

/// Colour `code` as `language` into one [`Line`] per source line, carrying multi-line strings and
/// comments across lines. Unknown languages use [`Role::Code`].
pub fn highlight_code(language: &str, code: &str) -> Vec<Line> {
    let mut hi = Highlighter::new(language);
    code.split('\n').map(|row| super::tagged_line(&hi.highlight_line(row, Paint::tagged()))).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Rust,
    Python,
    Js,
    Go,
    Java,
    C,
    Shell,
    Sql,
    Json,
    Yaml,
    Toml,
    Html,
    Css,
    Diff,
}

impl Lang {
    fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "rust" | "rs" => Some(Self::Rust),
            "python" | "py" | "py3" => Some(Self::Python),
            "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" | "mts" | "cts" => Some(Self::Js),
            "go" | "golang" => Some(Self::Go),
            "java" | "kotlin" | "kt" | "kts" => Some(Self::Java),
            "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Some(Self::C),
            "sh" | "shell" | "bash" | "zsh" | "fish" | "console" => Some(Self::Shell),
            "sql" | "sqlite" | "postgres" | "postgresql" | "mysql" => Some(Self::Sql),
            "json" | "jsonc" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "html" | "htm" | "xml" | "svg" => Some(Self::Html),
            "css" | "scss" | "less" => Some(Self::Css),
            "diff" | "patch" => Some(Self::Diff),
            _ => None,
        }
    }

    fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::Rust | Self::Js | Self::Go | Self::Java | Self::C | Self::Json => Some("//"),
            Self::Python | Self::Shell | Self::Yaml | Self::Toml => Some("#"),
            Self::Sql => Some("--"),
            Self::Html | Self::Css | Self::Diff => None,
        }
    }

    fn block_comment(self) -> Option<(&'static str, &'static str, bool)> {
        match self {
            Self::Rust | Self::Java => Some(("/*", "*/", true)),
            Self::Js | Self::Go | Self::C | Self::Sql | Self::Json | Self::Css => Some(("/*", "*/", false)),
            Self::Html => Some(("<!--", "-->", false)),
            Self::Python | Self::Shell | Self::Yaml | Self::Toml | Self::Diff => None,
        }
    }

    fn is_keyword(self, word: &str) -> bool {
        match self {
            Self::Rust => matches!(
                word,
                "as" | "async" | "await" | "break" | "const" | "continue" | "crate" | "dyn"
                    | "else" | "enum" | "extern" | "false" | "fn" | "for" | "if" | "impl" | "in"
                    | "let" | "loop" | "match" | "mod" | "move" | "mut" | "pub" | "ref"
                    | "return" | "self" | "Self" | "static" | "struct" | "super" | "trait"
                    | "true" | "type" | "unsafe" | "use" | "where" | "while"
            ),
            Self::Python => matches!(
                word,
                "and" | "as" | "assert" | "async" | "await" | "break" | "case" | "class"
                    | "continue" | "def" | "del" | "elif" | "else" | "except" | "False"
                    | "finally" | "for" | "from" | "global" | "if" | "import" | "in" | "is"
                    | "lambda" | "match" | "None" | "nonlocal" | "not" | "or" | "pass" | "raise"
                    | "return" | "True" | "try" | "while" | "with" | "yield"
            ),
            Self::Js => matches!(
                word,
                "as" | "async" | "await" | "break" | "case" | "catch" | "class" | "const"
                    | "continue" | "debugger" | "default" | "delete" | "do" | "else" | "enum"
                    | "export" | "extends" | "false" | "finally" | "for" | "from" | "function"
                    | "if" | "implements" | "import" | "in" | "instanceof" | "interface" | "let"
                    | "new" | "null" | "of" | "private" | "protected" | "public" | "readonly"
                    | "return" | "static" | "super" | "switch" | "this" | "throw" | "true"
                    | "try" | "type" | "typeof" | "undefined" | "var" | "void" | "while" | "yield"
            ),
            Self::Go => matches!(
                word,
                "break" | "case" | "chan" | "const" | "continue" | "default" | "defer" | "else"
                    | "fallthrough" | "false" | "for" | "func" | "go" | "goto" | "if" | "import"
                    | "interface" | "map" | "nil" | "package" | "range" | "return" | "select"
                    | "struct" | "switch" | "true" | "type" | "var"
            ),
            Self::Java => matches!(
                word,
                "abstract" | "as" | "boolean" | "break" | "by" | "byte" | "case" | "catch"
                    | "char" | "class" | "companion" | "const" | "continue" | "data" | "default"
                    | "do" | "double" | "else" | "enum" | "extends" | "false" | "final"
                    | "finally" | "float" | "for" | "fun" | "if" | "implements" | "import" | "in"
                    | "init" | "int" | "interface" | "is" | "lateinit" | "long" | "new" | "null"
                    | "object" | "open" | "override" | "package" | "private" | "protected"
                    | "public" | "record" | "return" | "sealed" | "short" | "static" | "super"
                    | "suspend" | "switch" | "this" | "throw" | "throws" | "true" | "try" | "val"
                    | "var" | "void" | "when" | "while"
            ),
            Self::C => matches!(
                word,
                "auto" | "bool" | "break" | "case" | "catch" | "char" | "class" | "const"
                    | "constexpr" | "continue" | "default" | "delete" | "do" | "double" | "else"
                    | "enum" | "explicit" | "extern" | "false" | "float" | "for" | "friend"
                    | "goto" | "if" | "inline" | "int" | "long" | "namespace" | "new" | "noexcept"
                    | "nullptr" | "NULL" | "operator" | "override" | "private" | "protected"
                    | "public" | "register" | "return" | "short" | "signed" | "sizeof" | "static"
                    | "struct" | "switch" | "template" | "this" | "throw" | "true" | "try"
                    | "typedef" | "typename" | "union" | "unsigned" | "using" | "virtual" | "void"
                    | "volatile" | "while"
            ),
            Self::Shell => matches!(
                word,
                "case" | "do" | "done" | "elif" | "else" | "esac" | "export" | "fi" | "for"
                    | "function" | "if" | "in" | "local" | "readonly" | "return" | "select"
                    | "set" | "then" | "unset" | "until" | "while" | "true" | "false"
            ),
            Self::Sql => {
                let up = word.to_ascii_uppercase();
                matches!(
                    up.as_str(),
                    "ALL" | "ALTER" | "AND" | "AS" | "ASC" | "BEGIN" | "BETWEEN" | "BY" | "CASE"
                        | "CHECK" | "COMMIT" | "CONSTRAINT" | "CREATE" | "CROSS" | "DEFAULT"
                        | "DELETE" | "DESC" | "DISTINCT" | "DROP" | "ELSE" | "END" | "EXISTS"
                        | "FALSE" | "FOREIGN" | "FROM" | "FULL" | "GROUP" | "HAVING" | "IF" | "IN"
                        | "INDEX" | "INNER" | "INSERT" | "INTO" | "IS" | "JOIN" | "KEY" | "LEFT"
                        | "LIKE" | "LIMIT" | "NOT" | "NULL" | "OFFSET" | "ON" | "OR" | "ORDER"
                        | "OUTER" | "PRIMARY" | "REFERENCES" | "RETURNING" | "RIGHT" | "ROLLBACK"
                        | "SELECT" | "SET" | "TABLE" | "THEN" | "TRUE" | "UNION" | "UNIQUE"
                        | "UPDATE" | "USING" | "VALUES" | "VIEW" | "WHEN" | "WHERE" | "WITH"
                )
            }
            Self::Json => matches!(word, "true" | "false" | "null"),
            Self::Yaml => matches!(word, "true" | "false" | "null" | "yes" | "no" | "on" | "off"),
            Self::Toml => matches!(word, "true" | "false"),
            Self::Html | Self::Css | Self::Diff => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Normal,
    BlockComment { end: &'static str, depth: usize, nested: bool },
    LongString { quote: char, triple: bool, raw_hashes: Option<usize>, escape: bool },
}

pub(super) struct Highlighter {
    lang: Option<Lang>,
    state: State,
}

impl Highlighter {
    pub(super) fn new(language: &str) -> Self {
        Self { lang: Lang::parse(language), state: State::Normal }
    }

    pub(super) fn highlight_line(&mut self, line: &str, paint: Paint) -> String {
        let Some(lang) = self.lang else {
            return paint.code_text(line);
        };
        if paint.depth() == crate::Depth::Plain || line.is_empty() {
            // Advance state even in Plain mode so behaviour is identical if resized/inspected.
            let mut sink = Vec::new();
            self.scan_line(lang, line, &mut sink);
            return paint.signs().write(line);
        }
        if lang == Lang::Diff {
            return highlight_diff(line, paint);
        }
        let mut tokens = Vec::new();
        self.scan_line(lang, line, &mut tokens);
        let mut out = String::with_capacity(line.len() + 32);
        let mut cur_role: Option<Role> = None;
        let mut buf = String::new();
        let flush = |cur_role: &mut Option<Role>, buf: &mut String, out: &mut String| {
            if let Some(role) = cur_role.take() {
                if !buf.is_empty() {
                    out.push_str(&paint.styled("", role, buf));
                    buf.clear();
                }
            }
        };
        for (role, text) in tokens {
            if cur_role == Some(role) {
                buf.push_str(text);
            } else {
                flush(&mut cur_role, &mut buf, &mut out);
                cur_role = Some(role);
                buf.push_str(text);
            }
        }
        flush(&mut cur_role, &mut buf, &mut out);
        out
    }

    fn scan_line<'a>(&mut self, lang: Lang, line: &'a str, out: &mut Vec<(Role, &'a str)>) {
        match lang {
            Lang::Diff => {
                out.push((Role::Text, line));
                return;
            }
            Lang::Html if self.state == State::Normal => {
                self.scan_html(line, out);
                return;
            }
            Lang::Css if self.state == State::Normal => {
                self.scan_css(line, out);
                return;
            }
            _ => {}
        }
        let mut at = 0;
        let bytes = line.as_bytes();
        // Leading YAML/TOML key or section header.
        if self.state == State::Normal && matches!(lang, Lang::Yaml | Lang::Toml) {
            if let Some(next) = scan_config_prefix(lang, line, out) {
                at = next;
            }
        }
        // C/C++ preprocessor directive at start of line.
        if self.state == State::Normal && lang == Lang::C {
            let lead = line.len() - line.trim_start().len();
            if line[lead..].starts_with('#') {
                if lead > 0 {
                    out.push((Role::Text, &line[..lead]));
                }
                let after = &line[lead + 1..];
                let ws = after.len() - after.trim_start().len();
                let word_end = after[ws..].bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'_').count();
                let end = lead + 1 + ws + word_end;
                out.push((Role::Keyword, &line[lead..end]));
                at = end;
            }
        }

        let mut after_fn_kw = false;
        while at < bytes.len() {
            match self.state {
                State::BlockComment { end, depth, nested } => {
                    at = self.consume_block_comment(lang, line, at, end, depth, nested, out);
                    continue;
                }
                State::LongString { quote, triple, raw_hashes, escape } => {
                    at = self.consume_long_string(line, at, quote, triple, raw_hashes, escape, out);
                    continue;
                }
                State::Normal => {}
            }

            let rest = &line[at..];
            // Block comment start.
            if let Some((open, close, nested)) = lang.block_comment() {
                if rest.starts_with(open) {
                    let start = at;
                    at += open.len();
                    self.state = State::BlockComment { end: close, depth: 1, nested };
                    at = self.consume_block_comment(lang, line, at, close, 1, nested, out);
                    // Merge the opening marker into the preceding comment slice if possible.
                    if let Some(last) = out.last_mut().filter(|(r, _)| *r == Role::Dim) {
                        *last = (Role::Dim, &line[start..at]);
                    } else {
                        out.push((Role::Dim, &line[start..at]));
                    }
                    continue;
                }
            }
            // Line comment.
            if let Some(prefix) = lang.line_comment() {
                if rest.starts_with(prefix) && (lang != Lang::Yaml || at == 0 || bytes[at - 1].is_ascii_whitespace()) {
                    out.push((Role::Dim, rest));
                    break;
                }
            }
            // Rust raw strings: r#"..."# or br#"..."#
            if lang == Lang::Rust {
                if let Some((prefix_len, hashes)) = rust_raw_string_start(rest) {
                    let start = at;
                    at += prefix_len;
                    self.state = State::LongString { quote: '"', triple: false, raw_hashes: Some(hashes), escape: false };
                    at = self.consume_long_string(line, at, '"', false, Some(hashes), false, out);
                    if let Some(last) = out.last_mut().filter(|(r, _)| *r == Role::Ok) {
                        *last = (Role::Ok, &line[start..at]);
                    } else {
                        out.push((Role::Ok, &line[start..at]));
                    }
                    after_fn_kw = false;
                    continue;
                }
            }
            // Triple-quoted strings (Python, Kotlin, TOML).
            if matches!(lang, Lang::Python | Lang::Java | Lang::Toml)
                && (rest.starts_with("\"\"\"") || (matches!(lang, Lang::Python | Lang::Toml) && rest.starts_with("'''")))
            {
                let quote = bytes[at] as char;
                let escape = !(lang == Lang::Toml && quote == '\'');
                let start = at;
                at += 3;
                self.state = State::LongString { quote, triple: true, raw_hashes: None, escape };
                at = self.consume_long_string(line, at, quote, true, None, escape, out);
                if let Some(last) = out.last_mut().filter(|(r, _)| *r == Role::Ok) {
                    *last = (Role::Ok, &line[start..at]);
                } else {
                    out.push((Role::Ok, &line[start..at]));
                }
                after_fn_kw = false;
                continue;
            }
            // Multi-line backtick strings (JS template literals, Go raw strings).
            if matches!(lang, Lang::Js | Lang::Go) && bytes[at] == b'`' {
                let escape = lang == Lang::Js;
                let start = at;
                at += 1;
                self.state = State::LongString { quote: '`', triple: false, raw_hashes: None, escape };
                at = self.consume_long_string(line, at, '`', false, None, escape, out);
                if let Some(last) = out.last_mut().filter(|(r, _)| *r == Role::Ok) {
                    *last = (Role::Ok, &line[start..at]);
                } else {
                    out.push((Role::Ok, &line[start..at]));
                }
                after_fn_kw = false;
                continue;
            }
            // Single-line strings / char literals.
            if bytes[at] == b'"' || (bytes[at] == b'\'' && can_start_single_quote(lang, line, at)) {
                let quote = bytes[at];
                let escape = !(lang == Lang::Toml && quote == b'\'') && !(lang == Lang::Shell && quote == b'\'');
                let end = scan_quoted(bytes, at, quote, escape);
                let is_json_key = lang == Lang::Json && line[end..].trim_start().starts_with(':');
                let role = if is_json_key { Role::Keyword } else { Role::Ok };
                out.push((role, &line[at..end]));
                at = end;
                after_fn_kw = false;
                continue;
            }
            // Numbers.
            if is_number_start(bytes, at) {
                let end = scan_number(bytes, at);
                out.push((Role::Number, &line[at..end]));
                at = end;
                after_fn_kw = false;
                continue;
            }
            // Identifiers, keywords, functions.
            if is_ident_start(bytes[at]) {
                let end = scan_ident(bytes, at);
                let word = &line[at..end];
                let next_non_ws = line[end..].bytes().find(|b| !b.is_ascii_whitespace());
                let role = if lang.is_keyword(word) {
                    after_fn_kw = matches!(word, "fn" | "def" | "func" | "function" | "fun");
                    Role::Keyword
                } else if after_fn_kw || next_non_ws == Some(b'(') || (lang == Lang::Rust && line[end..].starts_with('!')) {
                    after_fn_kw = false;
                    Role::Subheading
                } else {
                    after_fn_kw = false;
                    Role::Text
                };
                out.push((role, word));
                at = end;
                continue;
            }
            // Whitespace or punctuation.
            let ch_len = rest.chars().next().map_or(1, char::len_utf8);
            if !bytes[at].is_ascii_whitespace() {
                after_fn_kw = false;
            }
            out.push((Role::Text, &line[at..at + ch_len]));
            at += ch_len;
        }
    }

    fn consume_block_comment<'a>(
        &mut self,
        lang: Lang,
        line: &'a str,
        mut at: usize,
        end: &'static str,
        mut depth: usize,
        nested: bool,
        out: &mut Vec<(Role, &'a str)>,
    ) -> usize {
        let start = at;
        let open = lang.block_comment().map_or("/*", |(o, _, _)| o);
        while at < line.len() {
            if nested && line[at..].starts_with(open) {
                depth += 1;
                at += open.len();
            } else if line[at..].starts_with(end) {
                depth -= 1;
                at += end.len();
                if depth == 0 {
                    self.state = State::Normal;
                    out.push((Role::Dim, &line[start..at]));
                    return at;
                }
            } else {
                at += line[at..].chars().next().map_or(1, char::len_utf8);
            }
        }
        self.state = State::BlockComment { end, depth, nested };
        out.push((Role::Dim, &line[start..]));
        line.len()
    }

    fn consume_long_string<'a>(
        &mut self,
        line: &'a str,
        mut at: usize,
        quote: char,
        triple: bool,
        raw_hashes: Option<usize>,
        escape: bool,
        out: &mut Vec<(Role, &'a str)>,
    ) -> usize {
        let start = at;
        let bytes = line.as_bytes();
        while at < bytes.len() {
            if escape && bytes[at] == b'\\' {
                at = (at + 2).min(bytes.len());
                continue;
            }
            if let Some(hashes) = raw_hashes {
                if bytes[at] == b'"'
                    && bytes[at + 1..].len() >= hashes
                    && bytes[at + 1..at + 1 + hashes].iter().all(|&b| b == b'#')
                {
                    at += 1 + hashes;
                    self.state = State::Normal;
                    out.push((Role::Ok, &line[start..at]));
                    return at;
                }
                at += 1;
                continue;
            }
            if triple {
                let q = quote as u8;
                if bytes[at] == q && bytes.get(at + 1) == Some(&q) && bytes.get(at + 2) == Some(&q) {
                    at += 3;
                    self.state = State::Normal;
                    out.push((Role::Ok, &line[start..at]));
                    return at;
                }
                at += 1;
                continue;
            }
            if bytes[at] == quote as u8 {
                at += 1;
                self.state = State::Normal;
                out.push((Role::Ok, &line[start..at]));
                return at;
            }
            at += line[at..].chars().next().map_or(1, char::len_utf8);
        }
        out.push((Role::Ok, &line[start..]));
        line.len()
    }

    fn scan_html<'a>(&mut self, line: &'a str, out: &mut Vec<(Role, &'a str)>) {
        let mut at = 0;
        let bytes = line.as_bytes();
        while at < bytes.len() {
            if let State::BlockComment { end, depth, nested } = self.state {
                at = self.consume_block_comment(Lang::Html, line, at, end, depth, nested, out);
                continue;
            }
            if line[at..].starts_with("<!--") {
                let start = at;
                at += 4;
                self.state = State::BlockComment { end: "-->", depth: 1, nested: false };
                at = self.consume_block_comment(Lang::Html, line, at, "-->", 1, false, out);
                if let Some(last) = out.last_mut().filter(|(r, _)| *r == Role::Dim) {
                    *last = (Role::Dim, &line[start..at]);
                } else {
                    out.push((Role::Dim, &line[start..at]));
                }
                continue;
            }
            if bytes[at] == b'<' {
                let tag_end = line[at..].find('>').map_or(line.len(), |i| at + i + 1);
                scan_html_tag(&line[at..tag_end], out);
                at = tag_end;
                continue;
            }
            let next = line[at..].find('<').map_or(line.len(), |i| at + i);
            out.push((Role::Text, &line[at..next]));
            at = next;
        }
    }

    fn scan_css<'a>(&mut self, line: &'a str, out: &mut Vec<(Role, &'a str)>) {
        let mut at = 0;
        let bytes = line.as_bytes();
        while at < bytes.len() {
            if let State::BlockComment { end, depth, nested } = self.state {
                at = self.consume_block_comment(Lang::Css, line, at, end, depth, nested, out);
                continue;
            }
            if line[at..].starts_with("/*") {
                let start = at;
                at += 2;
                self.state = State::BlockComment { end: "*/", depth: 1, nested: false };
                at = self.consume_block_comment(Lang::Css, line, at, "*/", 1, false, out);
                if let Some(last) = out.last_mut().filter(|(r, _)| *r == Role::Dim) {
                    *last = (Role::Dim, &line[start..at]);
                } else {
                    out.push((Role::Dim, &line[start..at]));
                }
                continue;
            }
            if bytes[at] == b'"' || bytes[at] == b'\'' {
                let end = scan_quoted(bytes, at, bytes[at], true);
                out.push((Role::Ok, &line[at..end]));
                at = end;
                continue;
            }
            if bytes[at] == b'@' {
                let end = scan_css_word(bytes, at + 1);
                out.push((Role::Keyword, &line[at..end]));
                at = end;
                continue;
            }
            if bytes[at] == b'#' && bytes.get(at + 1).is_some_and(u8::is_ascii_hexdigit) {
                let end = at + 1 + bytes[at + 1..].iter().take_while(|b| b.is_ascii_hexdigit()).count();
                out.push((Role::Number, &line[at..end]));
                at = end;
                continue;
            }
            if is_number_start(bytes, at) {
                let mut end = scan_number(bytes, at);
                while end < bytes.len() && (bytes[end].is_ascii_alphabetic() || bytes[end] == b'%') {
                    end += 1;
                }
                out.push((Role::Number, &line[at..end]));
                at = end;
                continue;
            }
            if bytes[at].is_ascii_alphabetic() || bytes[at] == b'-' || bytes[at] == b'_' {
                let end = scan_css_word(bytes, at);
                let after = line[end..].trim_start();
                let role = if after.starts_with(':') && !after.starts_with("::") {
                    Role::Keyword
                } else if after.starts_with('(') {
                    Role::Subheading
                } else {
                    Role::Text
                };
                out.push((role, &line[at..end]));
                at = end;
                continue;
            }
            let ch_len = line[at..].chars().next().map_or(1, char::len_utf8);
            out.push((Role::Text, &line[at..at + ch_len]));
            at += ch_len;
        }
    }
}

fn highlight_diff(line: &str, paint: Paint) -> String {
    if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") || line.starts_with("index ") || line.starts_with("@@") {
        paint.role(Role::Dim, line)
    } else if line.starts_with('+') {
        paint.role(Role::Ok, line)
    } else if line.starts_with('-') {
        paint.role(Role::Bad, line)
    } else {
        paint.signs().write(line)
    }
}

fn scan_config_prefix<'a>(lang: Lang, line: &'a str, out: &mut Vec<(Role, &'a str)>) -> Option<usize> {
    let lead = line.len() - line.trim_start().len();
    let trimmed = &line[lead..];
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    if lang == Lang::Toml && trimmed.starts_with('[') {
        let end = trimmed.find(']').map_or(trimmed.len(), |i| {
            if trimmed[i..].starts_with("]]") { i + 2 } else { i + 1 }
        });
        if lead > 0 {
            out.push((Role::Text, &line[..lead]));
        }
        out.push((Role::Subheading, &line[lead..lead + end]));
        return Some(lead + end);
    }
    let delim = if lang == Lang::Toml { '=' } else { ':' };
    let key_start = if lang == Lang::Yaml && trimmed.starts_with("- ") { lead + 2 } else { lead };
    let rest = &line[key_start..];
    let pos = rest.find(delim)?;
    let key = &rest[..pos];
    if key.is_empty() || key.contains(['"', '\'', '#']) || (lang == Lang::Yaml && rest.as_bytes().get(pos + 1).is_some_and(|b| !b.is_ascii_whitespace())) {
        return None;
    }
    if key_start > 0 {
        out.push((Role::Text, &line[..key_start]));
    }
    out.push((Role::Keyword, key));
    out.push((Role::Text, &rest[pos..pos + 1]));
    Some(key_start + pos + 1)
}

fn scan_html_tag<'a>(tag: &'a str, out: &mut Vec<(Role, &'a str)>) {
    let bytes = tag.as_bytes();
    let mut at = 0;
    // `<`, `</`, `<!`
    if bytes.starts_with(b"</") || bytes.starts_with(b"<!") {
        out.push((Role::Text, &tag[..2]));
        at = 2;
    } else if bytes.starts_with(b"<") {
        out.push((Role::Text, &tag[..1]));
        at = 1;
    }
    let name_end = at + bytes[at..].iter().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')).count();
    if name_end > at {
        out.push((Role::Keyword, &tag[at..name_end]));
        at = name_end;
    }
    while at < bytes.len() {
        if bytes[at] == b'"' || bytes[at] == b'\'' {
            let end = scan_quoted(bytes, at, bytes[at], false);
            out.push((Role::Ok, &tag[at..end]));
            at = end;
        } else if bytes[at].is_ascii_alphabetic() || bytes[at] == b'_' {
            let end = at + bytes[at..].iter().take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')).count();
            out.push((Role::Subheading, &tag[at..end]));
            at = end;
        } else {
            let ch_len = tag[at..].chars().next().map_or(1, char::len_utf8);
            out.push((Role::Text, &tag[at..at + ch_len]));
            at += ch_len;
        }
    }
}

fn rust_raw_string_start(rest: &str) -> Option<(usize, usize)> {
    let bytes = rest.as_bytes();
    let start = if bytes.starts_with(b"br") { 2 } else if bytes.starts_with(b"r") { 1 } else { return None };
    let hashes = bytes[start..].iter().take_while(|&&b| b == b'#').count();
    (bytes.get(start + hashes) == Some(&b'"')).then_some((start + hashes + 1, hashes))
}

fn can_start_single_quote(lang: Lang, line: &str, at: usize) -> bool {
    if lang == Lang::Rust {
        // Distinguish char literal `'a'`, `'\n'`, `'\''` from lifetime `'a` or `'static`.
        let after = &line[at + 1..];
        let mut chars = after.chars();
        return match chars.next() {
            Some('\\') => {
                // Escape sequence ending with `'` within a few bytes.
                after[1..].find('\'').is_some_and(|i| i > 0 && i <= 10)
            }
            Some(c) if c != '\'' => chars.next() == Some('\''),
            _ => false,
        };
    }
    true
}

fn scan_quoted(bytes: &[u8], start: usize, quote: u8, escape: bool) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if escape && bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn is_number_start(bytes: &[u8], at: usize) -> bool {
    if !bytes[at].is_ascii_digit() {
        return false;
    }
    at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_')
}

fn scan_number(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    if bytes[i] == b'0' && bytes.get(i + 1).is_some_and(|b| matches!(b, b'x' | b'X' | b'b' | b'B' | b'o' | b'O')) {
        i += 2;
        while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if bytes.get(i).is_some_and(|&b| b == b'e' || b == b'E') {
        let mut j = i + 1;
        if bytes.get(j).is_some_and(|&b| b == b'+' || b == b'-') {
            j += 1;
        }
        if bytes.get(j).is_some_and(u8::is_ascii_digit) {
            i = j;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        }
    }
    // Rust / C numeric type suffix such as `u32`, `f64`, `usize`.
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn scan_ident(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    i
}

fn scan_css_word(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
        i += 1;
    }
    i
}

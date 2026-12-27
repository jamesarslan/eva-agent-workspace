//! Reads a line for PowerShell the way PowerShell does, and gives up on everything that could mean
//! more than it says: a value that only the run knows in the place of a program, a method that
//! changes something, an option it does not know. What comes out is all that the line runs.
use super::cmd_line::{again, sets};
use super::{as_program, put_variable, word, Selected, Step};
use crate::judge::{is_secret_path, own, program_name, Cmd, Redirect, RedirectKind, Word};
use std::collections::HashMap;

/// All that a line runs, or `None` when Eva cannot say it for certain.
pub(super) fn read(text: &str) -> Option<Vec<Step>> {
    let mut known = Vars::default();
    // What a variable holds can depend on lines that come after it in a loop.
    for _ in 0..5 {
        let mut trial = Line::new(text, known.clone(), true);
        trial.statements(None)?;
        let before = &known;
        let same = trial.vars.kinds == before.kinds && trial.vars.set == before.set && (trial.vars.lists, trial.vars.parts) == (before.lists, before.parts);
        known = Vars { values: HashMap::new(), ..trial.vars };
        if same {
            let mut line = Line::new(text, known, false);
            line.statements(None)?;
            return Some(line.out).filter(|steps| !steps.is_empty());
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Text or a number. Its methods only make other text.
    Text,
    /// Files or folders that a listing found.
    Found,
    /// Objects made of nothing but text, as out of JSON.
    Data,
    Other,
}

/// A value: each thing in it as a word. What only the run knows is a word that is `dynamic`.
#[derive(Clone)]
struct Val {
    words: Vec<Word>,
    kind: Kind,
    /// A listing of all there is, so that files with passwords can be in it.
    wide: bool,
    /// With all that is in the folders below.
    deep: bool,
    /// One text or number, which nothing can change in its place. A list that has two names can be
    /// changed through the other one.
    single: bool,
    /// File selections carried from `Get-ChildItem`, `Get-Item` or `Resolve-Path`.
    selected: Vec<Selected>,
}

impl Val {
    fn unknown(kind: Kind) -> Self {
        Self::of(vec![Word { dynamic: true, ..word("$") }], kind)
    }

    fn of(words: Vec<Word>, kind: Kind) -> Self {
        Self { words, kind, wide: false, deep: false, single: false, selected: Vec::new() }
    }

    /// The next value of a list.
    fn takes(&mut self, next: Val) {
        self.kind = both(self.kind, next.kind);
        (self.wide, self.deep, self.single) = (self.wide || next.wide, self.deep || next.deep, false);
        self.words.extend(next.words);
        self.selected.extend(next.selected);
    }

    /// The one text it is, when the line says it.
    fn text(&self) -> Option<&str> {
        match &self.words[..] {
            [one] if !one.dynamic && self.kind == Kind::Text => Some(&one.text),
            _ => None,
        }
    }
}

#[derive(Clone, Default)]
struct Vars {
    /// The value of a variable that gets one once, outside of blocks.
    values: HashMap<String, Val>,
    /// What it gets every time. `Other` when that differs.
    kinds: HashMap<String, Kind>,
    /// How often it gets a value. One in a block counts twice.
    set: HashMap<String, usize>,
    /// The line has a listing in which a file with passwords can be.
    lists: bool,
    /// The line changes a part of a value, as in `$x[0] = 1`.
    parts: bool,
}

struct Line {
    chars: Vec<char>,
    pos: usize,
    out: Vec<Step>,
    vars: Vars,
    /// Only looks which variables there are.
    trial: bool,
    /// What `$_` is in the blocks around this place.
    items: Vec<Val>,
    /// How many `{` are open.
    blocks: usize,
    /// How many `(` are open.
    brackets: usize,
    always: bool,
    /// A `Set-Location` came before. What .NET opens does not follow it.
    moved: bool,
    /// The line makes objects of its own, so a `.Name` can be anything.
    tables: bool,
    /// What the block here has given so far.
    gives: Option<(Kind, Vec<Selected>)>,
}

/// Parts of a file, a found line or a count that are text or a number.
const TEXTS: &[&str] = &["name", "basename", "extension", "directoryname", "line", "length", "count", "lines", "words", "linenumber", "fullname", "path"];

const ROUNDS: usize = 16;
const COMMANDS: usize = 400;

/// Variables of PowerShell that change what follows. Everything that begins with `ps` is one, too.
const RESERVED: &[&str] = &[
    "_", "args", "input", "this", "error", "true", "false", "null", "home", "pwd", "ofs", "host", "profile", "executioncontext", "myinvocation", "matches",
    "outputencoding", "shellid", "stacktrace", "nestedpromptlevel", "lastexitcode", "pid", "foreach", "switch", "event", "sender", "maximumhistorycount",
];

impl Line {
    fn new(text: &str, vars: Vars, trial: bool) -> Self {
        // A lone carriage return ends a line and a comment as well.
        let chars = text.replace("\r\n", "\n").replace('\r', "\n").chars().collect();
        let mut vars = vars;
        if trial {
            vars.set.clear();
        }
        Self { chars, pos: 0, out: Vec::new(), vars, trial, items: Vec::new(), blocks: 0, brackets: 0, always: true, moved: false, tables: false, gives: None }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    fn is_next(&self, text: &str) -> bool {
        text.chars().enumerate().all(|(i, c)| self.peek(i).is_some_and(|found| found.eq_ignore_ascii_case(&c)))
    }

    fn takes(&mut self, text: &str) -> bool {
        let found = self.is_next(text);
        self.pos += if found { text.chars().count() } else { 0 };
        found
    }

    fn blanks(&mut self) {
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
        if self.peek(0) == Some('#') {
            while self.peek(0).is_some_and(|c| c != '\n') {
                self.pos += 1;
            }
        }
    }

    fn lines(&mut self) {
        loop {
            self.blanks();
            if self.peek(0) != Some('\n') {
                return;
            }
            self.pos += 1;
        }
    }

    fn ends_word(&self) -> bool {
        self.peek(0).map_or(true, |c| " \t\n;|&(){},<>".contains(c))
    }

    /// Whether the statement begins with this word of the language.
    fn keyword(&mut self, name: &str) -> bool {
        let length = name.len();
        let ends = self.peek(length).map_or(true, |c| " \t\n;(){}".contains(c));
        ends && self.takes(name)
    }

    fn statements(&mut self, end: Option<char>) -> Option<()> {
        loop {
            self.lines();
            while self.peek(0) == Some(';') {
                self.pos += 1;
                self.lines();
            }
            if self.peek(0) == end {
                return Some(());
            }
            self.statement()?;
            self.blanks();
            if !(self.peek(0) == end || matches!(self.peek(0), Some(';' | '\n'))) {
                return None;
            }
        }
    }

    fn block(&mut self) -> Option<()> {
        self.lines();
        if !self.takes("{") {
            return None;
        }
        self.always = false;
        self.blocks += 1;
        let brackets = std::mem::take(&mut self.brackets);
        self.statements(Some('}'))?;
        self.brackets = brackets;
        self.blocks -= 1;
        self.pos += 1;
        Some(())
    }

    /// `( … )` of a condition.
    fn condition(&mut self) -> Option<Val> {
        self.lines();
        if self.peek(0) != Some('(') {
            return None;
        }
        self.in_brackets()
    }

    fn statement(&mut self) -> Option<()> {
        if self.keyword("if") {
            self.condition()?;
            self.block()?;
            loop {
                let after = self.pos;
                self.lines();
                if self.keyword("elseif") {
                    self.condition()?;
                    self.block()?;
                } else if self.keyword("else") {
                    return self.block();
                } else {
                    self.pos = after;
                    return Some(());
                }
            }
        }
        let first = self.out.len();
        if self.keyword("while") {
            self.condition()?;
            self.block()?;
            return self.goes_on(first);
        }
        if self.keyword("do") {
            self.block()?;
            self.lines();
            (self.keyword("while") || self.keyword("until")).then(|| self.condition()).flatten()?;
            return self.goes_on(first);
        }
        if self.is_next("foreach") && self.chars[self.pos + 7..].iter().find(|c| !c.is_whitespace()) == Some(&'(') {
            return self.goes_through();
        }
        if self.keyword("for") {
            self.blanks();
            if !self.takes("(") {
                return None;
            }
            self.blocks += 1;
            for end in [";", ";", ")"] {
                self.lines();
                if self.peek(0) != end.chars().next() {
                    self.statement()?;
                }
                self.lines();
                if !self.takes(end) {
                    return None;
                }
            }
            self.blocks -= 1;
            self.block()?;
            return self.goes_on(first);
        }
        if self.keyword("try") {
            self.block()?;
            let mut parts = 0;
            loop {
                let after = self.pos;
                self.lines();
                let catches = self.keyword("catch");
                if catches {
                    self.blanks();
                    while self.peek(0) == Some('[') {
                        self.type_name()?;
                        self.blanks();
                        self.takes(",");
                        self.blanks();
                    }
                } else if !self.keyword("finally") {
                    self.pos = after;
                    return (parts > 0).then_some(());
                }
                // In `catch` it is the error.
                self.with_item(Val::unknown(Kind::Other), |line| if catches { line.block() } else { Some(()) })?;
                if !catches {
                    self.block()?;
                }
                parts += 1;
            }
        }
        if ["break", "continue"].iter().any(|name| self.keyword(name)) {
            return Some(());
        }
        if ["exit", "return", "throw"].iter().any(|name| self.keyword(name)) {
            self.blanks();
            let given = if self.ends_word() && self.peek(0) != Some('(') { Vec::new() } else { self.gives_all()?.words };
            return self.push(Cmd { words: as_program("echo", false, given), ..Cmd::default() });
        }
        const OTHERS: &[&str] = &[
            "switch", "function", "filter", "workflow", "configuration", "class", "enum", "using", "param", "begin", "process", "end", "dynamicparam", "trap", "data", "clean",
            "elseif", "else", "catch", "finally", "until", "in",
        ];
        if OTHERS.iter().any(|name| self.keyword(name)) {
            return None;
        }
        if self.peek(0) == Some('$') && self.assignment()? {
            return Some(());
        }
        self.gives_all().map(|_| ())
    }

    /// A statement whose value goes out of the block around it.
    fn gives_all(&mut self) -> Option<Val> {
        let given = self.chain()?;
        match &mut self.gives {
            Some((kind, selected)) => {
                *kind = both(*kind, given.kind);
                selected.extend(given.selected.iter().cloned());
            }
            None => self.gives = Some((given.kind, given.selected.clone())),
        }
        Some(given)
    }

    /// What a loop does once more. Nobody knows how often it goes round.
    fn goes_on(&mut self, first: usize) -> Option<()> {
        again(&mut self.out, first)?;
        (self.out.len() < COMMANDS).then_some(())
    }

    fn with_item(&mut self, item: Val, read: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        self.items.push(item);
        read(self)?;
        self.items.pop();
        Some(())
    }

    /// `$x = …`, `$x += …`, `$x++` and `$env:X = …`. Says whether the statement was one.
    fn assignment(&mut self) -> Option<bool> {
        let from = self.pos;
        let name = self.name();
        // `$x.version = '2'` and `$x['a'] = 1`
        let part = self.part_of_value();
        self.blanks();
        let sign = ["=", "+=", "-=", "*=", "/=", "%=", "++", "--"].into_iter().find(|sign| self.is_next(sign));
        let Some((name, sign)) = name.zip(sign).filter(|(name, _)| !name.is_empty()) else {
            self.pos = from;
            return Some(false);
        };
        self.pos += sign.len();
        if let Some(variable) = name.strip_prefix("env:").filter(|_| !part) {
            self.lines();
            let given = self.chain()?;
            let words = given.text().filter(|_| sign == "=").and_then(|value| sets(variable, value))?;
            self.push(Cmd { words, ..Cmd::default() })?;
            return Some(true);
        }
        if name == "null" && sign == "=" {
            self.lines();
            return self.chain().map(|_| true);
        }
        if name.contains(':') || name.starts_with("ps") || RESERVED.contains(&name.as_str()) {
            return None;
        }
        let given = if sign.len() == 2 && !sign.ends_with('=') {
            Val::unknown(Kind::Text)
        } else {
            self.lines();
            self.chain()?
        };
        if part {
            // A list or a file can have a second name, and a file goes elsewhere with another `PSPath`.
            let known = self.vars.kinds.get(&name).copied();
            let harmless = |kind| matches!(kind, Kind::Text | Kind::Data);
            self.vars.parts = true;
            return (self.trial || known.is_some_and(harmless) && harmless(given.kind)).then_some(true);
        }
        let given = if sign == "=" {
            given
        } else {
            Val { words: Val::unknown(given.kind).words, ..given }
        };
        self.gets(&name, given);
        Some(true)
    }

    /// Passes `.name` and `['name']` after a variable. Says whether there was one.
    fn part_of_value(&mut self) -> bool {
        let from = self.pos;
        loop {
            let at = self.pos;
            if self.peek(0) == Some('.') && self.peek(1).is_some_and(|c| c.is_ascii_alphabetic()) {
                self.pos += 1;
                self.letters();
                continue;
            }
            let rest = &self.chars[at..];
            let length = rest.iter().position(|c| *c == ']').unwrap_or(0);
            let plain = |c: &char| c.is_ascii_alphanumeric() || "'_-".contains(*c);
            if length < 2 || rest[0] != '[' || !rest[1..length].iter().all(plain) {
                return at != from;
            }
            self.pos += length + 1;
        }
    }

    fn gets(&mut self, name: &str, given: Val) {
        if !self.trial {
            self.vars.values.insert(name.to_string(), given);
            return;
        }
        let kind = self.vars.kinds.entry(name.to_string()).or_insert(given.kind);
        *kind = both(*kind, given.kind);
        *self.vars.set.entry(name.to_string()).or_default() += if self.blocks == 0 && self.brackets == 0 { 1 } else { 2 };
        self.vars.values.insert(name.to_string(), given);
    }

    /// `foreach ($x in …) { … }`, once for each thing the line names.
    fn goes_through(&mut self) -> Option<()> {
        self.pos += 7;
        self.lines();
        if !self.takes("(") {
            return None;
        }
        self.lines();
        let name = self.name().filter(|name| !name.is_empty() && !name.contains(':') && !name.starts_with("ps") && !RESERVED.contains(&name.as_str()))?;
        self.lines();
        if !self.keyword("in") {
            return None;
        }
        self.lines();
        self.brackets += 1;
        let all = self.chain()?;
        self.brackets -= 1;
        self.lines();
        if !self.takes(")") {
            return None;
        }
        let once = self.trial || self.vars.set.get(&name) == Some(&1);
        let kind = self.vars.kinds.entry(name.clone()).or_insert(all.kind);
        *kind = both(*kind, all.kind);
        // The loop is the one thing that gives it a value, also when the loop stands in a block.
        *self.vars.set.entry(name.clone()).or_default() += usize::from(self.trial);
        self.each(&all, |line, one| {
            line.vars.values.insert(name.clone(), if once { one } else { Val::unknown(Kind::Other) });
            line.block()
        })?;
        self.vars.values.remove(&name);
        Some(())
    }

    /// Reads what comes next once for each thing in `all`.
    fn each(&mut self, all: &Val, mut body: impl FnMut(&mut Self, Val) -> Option<()>) -> Option<()> {
        let (from, first) = (self.pos, self.out.len());
        let rounds = if self.trial { all.words.len().min(1) } else { all.words.len() };
        if rounds > ROUNDS {
            return None;
        }
        for (i, one) in all.words.iter().take(rounds).enumerate() {
            self.pos = from;
            let selected = if all.selected.len() == all.words.len() { vec![all.selected[i].clone()] } else { all.selected.clone() };
            body(self, Val { words: vec![one.clone()], single: all.kind == Kind::Text, selected, ..all.clone() })?;
        }
        if rounds == 0 {
            body(self, Val::unknown(Kind::Other))?;
        }
        if rounds == 0 || all.words.iter().any(|w| w.dynamic || w.glob) { self.goes_on(first) } else { Some(()) }
    }

    /// Pipelines with `&&` and `||` between them.
    fn chain(&mut self) -> Option<Val> {
        let mut last = self.pipeline()?;
        loop {
            self.blanks();
            if !(self.takes("&&") || self.takes("||")) {
                return Some(last);
            }
            self.always = false;
            self.lines();
            self.pipeline()?;
            last = Val::unknown(Kind::Other);
        }
    }

    fn pipeline(&mut self) -> Option<Val> {
        let mut before: Option<Val> = None;
        loop {
            self.blanks();
            let is_value = self.peek(0).is_some_and(|c| "$('\"[@!,".contains(c) || c.is_ascii_digit()) || self.peek(0) == Some('-') && !self.is_next("--");
            let given = match before.take() {
                None if is_value => {
                    let given = self.expression()?;
                    let mut cmd = Cmd { words: as_program("echo", false, given.words.clone()), ..Cmd::default() };
                    self.blanks();
                    while self.redirect(&mut cmd)? {
                        self.blanks();
                    }
                    self.push(cmd)?;
                    given
                }
                before => self.command(before)?,
            };
            self.blanks();
            if self.peek(0) != Some('|') || self.peek(1) == Some('|') {
                return Some(given);
            }
            self.pos += 1;
            self.lines();
            before = Some(given);
        }
    }

    fn push(&mut self, cmd: Cmd) -> Option<()> {
        self.push_selected(cmd, Vec::new())
    }

    fn push_selected(&mut self, mut cmd: Cmd, selected: Vec<Selected>) -> Option<()> {
        cmd.nested = self.brackets > 0;
        if let Some(first) = cmd.words.first_mut() {
            // The words of bash, such as `if`, mean nothing here.
            first.quoted = true;
        }
        self.out.push(Step { selected, ..Step::new(cmd, self.always) });
        (self.out.len() < COMMANDS).then_some(())
    }

    /// `( … )` with one pipeline in it.
    fn in_brackets(&mut self) -> Option<Val> {
        self.pos += 1;
        self.brackets += 1;
        self.lines();
        let given = self.chain()?;
        self.lines();
        self.brackets -= 1;
        self.takes(")").then_some(given)
    }

    // ---- values

    fn expression(&mut self) -> Option<Val> {
        const TEXTS: &[&str] = &["replace", "creplace", "ireplace", "split", "csplit", "isplit", "join", "f"];
        const OTHERS: &[&str] = &[
            "eq", "ne", "gt", "ge", "lt", "le", "like", "notlike", "match", "notmatch", "contains", "notcontains", "in", "notin", "and", "or", "xor", "is", "isnot", "band",
            "bor", "ceq", "cne", "clike", "cnotlike", "cmatch", "cnotmatch", "ccontains", "ieq", "ine", "ilike", "imatch",
        ];
        let mut all = self.with_signs()?;
        loop {
            self.blanks();
            match (self.peek(0), self.peek(1)) {
                (Some(','), _) => {
                    self.pos += 1;
                    self.lines();
                    let next = self.with_signs()?;
                    all.takes(next);
                }
                (Some('.'), Some('.')) => {
                    self.pos += 2;
                    self.blanks();
                    let next = self.with_signs()?;
                    // Numbers, whichever they are. Of two letters PowerShell makes letters: `'.'..'.'`.
                    let is_number = |given: &Val| given.text().is_some_and(|text| !given.words[0].quoted && text.starts_with(|c: char| c.is_ascii_digit()));
                    all = if is_number(&all) || is_number(&next) { Val::of(vec![word("1"), word("2")], Kind::Text) } else { Val::unknown(Kind::Text) };
                }
                (Some('-'), Some(c)) if c.is_ascii_alphabetic() => {
                    self.pos += 1;
                    let name: String = self.letters();
                    let text = TEXTS.contains(&name.as_str());
                    if !text && !OTHERS.contains(&name.as_str()) {
                        return None;
                    }
                    self.lines();
                    if self.peek(0) == Some('{') {
                        self.with_item(Val::unknown(Kind::Other), Self::block)?;
                    } else {
                        self.with_signs()?;
                    }
                    all = Val::unknown(if text { Kind::Text } else { Kind::Other });
                }
                (Some('+' | '-' | '*' | '/' | '%'), next) if next != Some('=') && next != self.peek(0) => {
                    self.pos += 1;
                    self.lines();
                    let next = self.with_signs()?;
                    let text = all.kind == Kind::Text && next.kind == Kind::Text;
                    let mut selected = std::mem::take(&mut all.selected);
                    selected.extend(next.selected);
                    all = Val { selected, ..Val::unknown(if text { Kind::Text } else { Kind::Other }) };
                }
                _ => return Some(all),
            }
        }
    }

    fn letters(&mut self) -> String {
        let from = self.pos;
        while self.peek(0).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            self.pos += 1;
        }
        self.chars[from..self.pos].iter().collect::<String>().to_ascii_lowercase()
    }

    /// A value with `!`, `-not`, `-` or a type before it.
    fn with_signs(&mut self) -> Option<Val> {
        self.blanks();
        if self.takes("!") || self.is_next("-not") && self.takes("-not") {
            self.with_signs()?;
            return Some(Val::unknown(Kind::Other));
        }
        if self.peek(0) == Some(',') || self.peek(0) == Some('-') && self.peek(1).is_some_and(|c| c.is_ascii_digit() || c == '$' || c == '(') {
            self.pos += 1;
            return self.with_signs();
        }
        if self.peek(0) != Some('[') {
            return self.primary();
        }
        const TYPES: &[&str] = &["int", "int32", "int64", "long", "double", "decimal", "string", "string[]", "int[]", "bool", "datetime", "timespan", "version", "char", "array", "object[]", "pscustomobject", "ordered", "math"];
        let name = self.type_name()?;
        if self.takes("::") {
            let given = self.of_type(&name)?;
            return self.members(given);
        }
        if !TYPES.contains(&name.as_str()) {
            return None;
        }
        self.blanks();
        let given = self.with_signs()?;
        Some(match name.as_str() {
            "string" if given.text().is_some() => given,
            "pscustomobject" | "ordered" => Val::unknown(if given.kind == Kind::Data { Kind::Data } else { Kind::Other }),
            "array" | "object[]" => Val::unknown(Kind::Other),
            _ => Val::unknown(Kind::Text),
        })
    }

    /// `[System.IO.File]` is `io.file`.
    fn type_name(&mut self) -> Option<String> {
        self.pos += 1;
        let from = self.pos;
        while self.peek(0).is_some_and(|c| c.is_ascii_alphanumeric() || c == '.') || self.is_next("[]") {
            self.pos += if self.peek(0) == Some('[') { 2 } else { 1 };
        }
        let name = self.chars[from..self.pos].iter().collect::<String>().to_ascii_lowercase();
        let name = name.strip_prefix("system.").unwrap_or(&name).to_string();
        self.takes("]").then_some(name)
    }

    /// What stands after `[Type]::`. Only what reads or writes a file that is named, or works on
    /// values.
    fn of_type(&mut self, name: &str) -> Option<Val> {
        let member = self.letters();
        let args = if self.peek(0) == Some('(') { Some(self.values()?) } else { None };
        let gives = |kind| Some(Val::unknown(kind));
        match (name, member.as_str(), args) {
            ("io.file", "readalltext" | "readalllines" | "readlines" | "readallbytes" | "exists", Some(args)) if !self.moved => {
                self.on_file("cat", args.first()?)?;
                gives(if member == "exists" { Kind::Other } else { Kind::Text })
            }
            ("io.file", "writealltext" | "writealllines" | "appendalltext" | "appendalllines", Some(args)) if !self.moved && args.len() > 1 => {
                self.on_file("tee", &args[0])?;
                gives(Kind::Other)
            }
            ("io.path", "combine" | "join" | "getfilename" | "getextension" | "getdirectoryname" | "getfilenamewithoutextension" | "changeextension", Some(_)) => gives(Kind::Text),
            ("math", _, _) | ("string", "join" | "format" | "isnullorempty" | "isnullorwhitespace" | "empty" | "concat", _) => gives(Kind::Text),
            ("datetime", "now" | "utcnow" | "today", None) | ("text.encoding" | "stringcomparison", _, None) => gives(Kind::Other),
            ("environment", "newline" | "osversion" | "processorcount" | "is64bitoperatingsystem" | "version", None) => gives(Kind::Other),
            ("guid", "newguid", Some(_)) => gives(Kind::Other),
            ("int" | "int32" | "int64" | "double" | "decimal" | "long", "parse" | "maxvalue" | "minvalue", _) => gives(Kind::Text),
            _ => None,
        }
    }

    fn on_file(&mut self, program: &str, file: &Val) -> Option<()> {
        let is_pattern = |w: &Word| if file.kind == Kind::Found { file.wide } else { w.text.contains(['*', '?']) };
        let one = file.words.first().filter(|w| file.words.len() == 1 && !w.dynamic && !is_pattern(w))?.clone();
        let selected = if program == "cat" { file.selected.clone() } else { as_writes(&file.selected) };
        self.push_selected(Cmd { words: as_program(program, false, vec![one]), ..Cmd::default() }, selected)
    }

    /// `(a, b)` after a method. `(` comes next.
    fn values(&mut self) -> Option<Vec<Val>> {
        self.pos += 1;
        self.brackets += 1;
        let mut all = Vec::new();
        self.lines();
        while !self.takes(")") {
            if !all.is_empty() && !self.takes(",") {
                return None;
            }
            self.lines();
            all.push(self.operand()?);
            self.lines();
        }
        self.brackets -= 1;
        Some(all)
    }

    /// One value between commas, with its signs.
    fn operand(&mut self) -> Option<Val> {
        let first = self.with_signs()?;
        self.blanks();
        if matches!(self.peek(0), Some(',' | ')' | '\n')) {
            return Some(first);
        }
        if !matches!(self.peek(0), Some('+' | '-' | '*' | '/' | '%')) || self.peek(1).is_some_and(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        self.pos += 1;
        self.lines();
        self.operand()?;
        Some(Val::unknown(first.kind))
    }

    fn primary(&mut self) -> Option<Val> {
        let given = match self.peek(0)? {
            '\'' | '"' => Val { single: true, ..Val::of(vec![self.quoted()?], Kind::Text) },
            '$' if self.peek(1) == Some('(') => {
                self.pos += 1;
                self.in_brackets()?
            }
            '$' => self.variable()?,
            '(' => self.in_brackets()?,
            '@' => match self.peek(1)? {
                '(' => {
                    self.pos += 1;
                    let empty = self.chars[self.pos + 1..].iter().find(|c| !c.is_whitespace()) == Some(&')');
                    if empty {
                        self.pos = self.pos + 1 + self.chars[self.pos + 1..].iter().position(|c| *c == ')')? + 1;
                        Val::unknown(Kind::Other)
                    } else {
                        Val { single: false, ..self.in_brackets()? }
                    }
                }
                '{' => self.table()?,
                '\'' => self.long_text()?,
                _ => return None,
            },
            c if c.is_ascii_digit() => {
                let from = self.pos;
                while self.peek(0).is_some_and(|c| c.is_ascii_alphanumeric() || c == '.') && !self.is_next("..") {
                    self.pos += 1;
                }
                let text: String = self.chars[from..self.pos].iter().collect();
                let lower = text.to_ascii_lowercase();
                let digits = ["kb", "mb", "gb", "tb", "l", "d"].iter().find_map(|end| lower.strip_suffix(end)).unwrap_or(&lower);
                let number = digits.parse::<f64>().is_ok() || digits.strip_prefix("0x").is_some_and(|hex| u64::from_str_radix(hex, 16).is_ok());
                number.then(|| Val { single: true, ..Val::of(vec![word(&text)], Kind::Text) })?
            }
            _ => return None,
        };
        self.members(given)
    }

    /// `.Name`, `.Trim()` and `[0]` after a value.
    fn members(&mut self, mut given: Val) -> Option<Val> {
        const METHODS: &[&str] = &[
            "tostring", "trim", "trimend", "trimstart", "split", "contains", "startswith", "endswith", "indexof", "lastindexof", "substring", "tolower", "toupper",
            "tolowerinvariant", "toupperinvariant", "padleft", "padright", "gettype", "tochararray", "equals", "adddays", "addhours", "addminutes", "touniversaltime", "containskey",
        ];
        loop {
            if self.peek(0) == Some('[') {
                self.pos += 1;
                self.brackets += 1;
                self.expression()?;
                self.brackets -= 1;
                self.blanks();
                if !self.takes("]") {
                    return None;
                }
                given = if given.kind == Kind::Found { given } else { Val::unknown(given.kind) };
                continue;
            }
            if self.peek(0) != Some('.') || !self.peek(1).is_some_and(|c| c.is_ascii_alphabetic() || c == '_') {
                return if self.is_next("::") || self.is_next("?.") { None } else { Some(given) };
            }
            self.pos += 1;
            let name = self.letters();
            if self.peek(0) == Some('(') {
                self.values()?;
                // `.Replace` of a file writes another one.
                let text = name == "replace" && (self.trial || given.kind == Kind::Text);
                if !text && !METHODS.contains(&name.as_str()) {
                    return None;
                }
                given = Val::unknown(Kind::Text);
            } else if !(given.kind == Kind::Found && matches!(name.as_str(), "fullname" | "path")) {
                let text = TEXTS.contains(&name.as_str()) && !self.tables;
                let data = given.kind == Kind::Data && !name.starts_with("ps");
                given = Val::unknown(if text { Kind::Text } else if data { Kind::Data } else { Kind::Other });
            }
        }
    }

    /// `@{ a = 1; b = { … } }`.
    fn table(&mut self) -> Option<Val> {
        self.pos += 2;
        self.tables = true;
        self.brackets += 1;
        let mut kind = Kind::Data;
        loop {
            self.lines();
            while self.takes(";") {
                self.lines();
            }
            if self.takes("}") {
                self.brackets -= 1;
                return Some(Val::unknown(kind));
            }
            let named = if matches!(self.peek(0), Some('\'' | '"')) { !self.quoted()?.dynamic } else { !self.letters().is_empty() };
            self.blanks();
            if !named || !self.takes("=") {
                return None;
            }
            self.lines();
            if self.peek(0) == Some('{') {
                // Its `$_` belongs to the command that gets the table.
                self.with_item(Val::unknown(Kind::Other), Self::block)?;
                kind = Kind::Other;
            } else if !matches!(self.chain()?.kind, Kind::Text | Kind::Data) {
                kind = Kind::Other;
            }
            self.blanks();
            if !matches!(self.peek(0), Some(';' | '\n' | '}')) {
                return None;
            }
        }
    }

    /// `@'` and lines of text up to `'@`.
    fn long_text(&mut self) -> Option<Val> {
        self.pos += 2;
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
        if !self.takes("\n") {
            return None;
        }
        self.pos -= 1;
        let from = self.pos + 1;
        while !self.is_next("\n'@") {
            self.pos += 1;
            if self.pos >= self.chars.len() {
                return None;
            }
        }
        let text: String = self.chars[from.min(self.pos)..self.pos].iter().collect();
        self.pos += 3;
        Some(Val { single: true, ..Val::of(vec![Word { quoted: true, ..word(&text) }], Kind::Text) })
    }

    /// Text in quotes. The curly ones count as quotes as well, so Eva asks when there is one.
    fn quoted(&mut self) -> Option<Word> {
        let end = self.peek(0)?;
        self.pos += 1;
        let mut w = Word { quoted: true, ..Word::default() };
        loop {
            let c = self.peek(0)?;
            match c {
                _ if c == end => {
                    self.pos += 1;
                    if self.peek(0) != Some(end) {
                        w.glob = w.text.contains(['*', '?', '[']);
                        return Some(w);
                    }
                    w.text.push(c);
                    self.pos += 1;
                }
                '\u{2018}'..='\u{201b}' if end == '\'' => return None,
                '\u{201c}'..='\u{201e}' if end == '"' => return None,
                '`' if end == '"' => {
                    w.text.push(match self.peek(1)? {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        c @ ('"' | '$' | '`' | '\'') => c,
                        _ => return None,
                    });
                    self.pos += 2;
                }
                '$' if end == '"' && self.peek(1) == Some('(') => {
                    self.pos += 1;
                    let given = self.in_brackets()?;
                    put(&mut w, &given);
                }
                '$' if end == '"' && self.peek(1).is_some_and(|c| c.is_ascii_alphabetic() || "_{$^?:".contains(c)) => {
                    let given = self.variable()?;
                    put(&mut w, &given);
                    if self.peek(0) == Some(':') && self.peek(1).is_some_and(|c| c.is_ascii_alphanumeric()) {
                        return None;
                    }
                }
                _ => {
                    w.text.push(c);
                    self.pos += 1;
                }
            }
        }
    }

    /// The name after `$` in lower case: `x`, `env:path`, `_`. `None` when it is written in another
    /// way, such as `${x}`.
    fn name(&mut self) -> Option<String> {
        if !self.takes("$") {
            return None;
        }
        let from = self.pos;
        while self.peek(0).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':' && self.peek(1).is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')) {
            self.pos += 1;
        }
        if self.pos == from && self.takes("?") {
            return Some("?".into());
        }
        Some(self.chars[from..self.pos].iter().collect::<String>().to_ascii_lowercase()).filter(|name| !name.is_empty())
    }

    fn variable(&mut self) -> Option<Val> {
        let name = self.name()?;
        if let Some(variable) = name.strip_prefix("env:") {
            let mut w = Word::default();
            put_variable(&mut w, variable, true);
            return Some(Val { single: true, ..Val::of(vec![w], Kind::Text) });
        }
        if name.contains(':') || self.is_next("::") {
            return None;
        }
        if matches!(name.as_str(), "_" | "psitem") {
            return Some(self.items.last().cloned().unwrap_or_else(|| Val::unknown(Kind::Other)));
        }
        if name == "home" {
            let mut w = Word::default();
            put_variable(&mut w, "home", true);
            return Some(Val { single: true, ..Val::of(vec![w], Kind::Text) });
        }
        let kind = self.vars.kinds.get(&name).copied().filter(|kind| matches!(kind, Kind::Text | Kind::Data)).unwrap_or(Kind::Other);
        // The trial takes the last value for the only one, so it reads at least as much.
        let once = self.trial || self.vars.set.get(&name) == Some(&1);
        let value = self.vars.values.get(&name).filter(|_| once).cloned();
        let value = value.filter(|value| value.single || !self.vars.parts).unwrap_or_else(|| Val::unknown(kind));
        Some(if matches!(value.kind, Kind::Text | Kind::Data) && value.kind != kind { Val { kind: Kind::Other, ..value } } else { value })
    }

    // ---- commands

    /// At `>`, `2>`, `*>>` or `2>&1`: takes it into the command. Says whether there was one.
    fn redirect(&mut self, cmd: &mut Cmd) -> Option<bool> {
        let stream = usize::from(self.peek(0).is_some_and(|c| matches!(c, '1'..='6' | '*')) && self.peek(1) == Some('>'));
        if self.peek(stream) != Some('>') {
            return if self.peek(0) == Some('<') { None } else { Some(false) };
        }
        self.pos += stream + 1;
        if self.takes("&1") {
            return self.ends_word().then_some(true);
        }
        self.takes(">");
        self.blanks();
        if self.is_next("$null") {
            self.pos += 5;
            cmd.redirects.push(Redirect { kind: RedirectKind::Write, target: word("/dev/null") });
            return self.ends_word().then_some(true);
        }
        let to = self.argument()?;
        let target = to.words.first().filter(|w| to.words.len() == 1 && !w.dynamic)?;
        cmd.redirects.push(Redirect { kind: RedirectKind::Write, target: Word { text: target.text.replace('\\', "/"), ..target.clone() } });
        Some(true)
    }

    /// One word after a command, or a list of them.
    fn argument(&mut self) -> Option<Val> {
        let mut all = self.one_argument()?;
        loop {
            self.blanks();
            if self.peek(0) != Some(',') {
                return Some(all);
            }
            self.pos += 1;
            self.lines();
            let next = self.one_argument()?;
            all.takes(next);
        }
    }

    fn one_argument(&mut self) -> Option<Val> {
        let c = self.peek(0)?;
        if matches!(c, '\'' | '"' | '(') || c == '@' || c == '$' && self.peek(1) == Some('(') {
            let given = self.primary()?;
            return self.ends_word().then_some(given);
        }
        let mut w = Word::default();
        if c == '$' {
            let value = self.variable()?;
            let from = self.pos;
            let given = self.members(value.clone())?;
            if self.ends_word() {
                return Some(given);
            }
            // `$folder\a.txt`
            if self.pos != from {
                return None;
            }
            put(&mut w, &value);
        }
        while !self.ends_word() {
            let c = self.peek(0)?;
            match c {
                '$' if self.peek(1).is_some_and(|c| c.is_ascii_alphabetic() || c == '_') => {
                    let given = self.variable()?;
                    put(&mut w, &given);
                    continue;
                }
                // `--format="%h %s"`
                '\'' | '"' => {
                    let part = self.quoted()?;
                    put(&mut w, &Val::of(vec![part], Kind::Text));
                    w.quoted = true;
                    continue;
                }
                '$' | '`' => return None,
                _ if !c.is_ascii() || c.is_control() => return None,
                _ => w.text.push(c),
            }
            self.pos += 1;
        }
        // `a(b)` and `a{b}` are more than one word for some programs.
        if w.text.is_empty() || matches!(self.peek(0), Some('(' | '{')) || w.text.starts_with("--%") {
            return None;
        }
        w.glob |= w.text.contains(['*', '?', '[']);
        Some(Val::of(vec![w], Kind::Text))
    }

    fn command(&mut self, piped: Option<Val>) -> Option<Val> {
        let called = self.peek(0) == Some('&');
        if called {
            self.pos += 1;
            self.blanks();
        }
        let name = match self.peek(0)? {
            '\'' | '"' if called => {
                let name = self.quoted()?;
                self.ends_word().then_some(name)?
            }
            '\'' | '"' | '(' | '$' | '@' => return None,
            _ => self.one_argument()?.words.remove(0),
        };
        if name.dynamic || name.text.is_empty() {
            return None;
        }
        let lower = name.text.to_ascii_lowercase();
        if let Some(known) = CMDLETS.iter().find(|known| known.names.contains(&lower.as_str())) {
            return self.cmdlet(known, piped);
        }
        // Names that PowerShell gives to something else, or that another version of it does.
        const OTHERS: &[&str] = &[
            "curl", "wget", "fc", "man", "help", "set", "start", "kill", "h", "r", "history", "more", "oss", "trace", "mount", "lp", "pause", "prompt", "clear", "sc", "sv", "si",
            "sp", "spps", "saps", "iex", "icm", "iwr", "irm", "nal", "sal", "ipmo", "nmo", "rmo", "clv", "rv", "nv", "ii", "gsv", "gwmi", "iwmi", "swmi", "rwmi", "ise",
            "epal", "ipal", "exsn", "etsn", "nsn", "rsn", "sajb", "rcjb", "rjb", "sbp", "cd..", "cd\\", "..", ".",
        ];
        if name.glob || OTHERS.contains(&lower.as_str()) || lower.contains(':') && !own::has_drive(&lower) {
            return None;
        }
        self.program(name, piped)
    }

    /// A program with the words as it gets them.
    fn program(&mut self, name: Word, piped: Option<Val>) -> Option<Val> {
        let mut cmd = Cmd { piped_in: piped.is_some(), words: vec![name], ..Cmd::default() };
        // A `.cmd` file reads its words again, and PowerShell puts no quotes around these signs.
        let own_name = program_name(&cmd.words[0].text);
        let reads_once = ["git", "cargo", "python", "node", "rustc", "rg", "dotnet", "go", "java", "docker", "gh", "findstr", "powershell", "pwsh", "bash", "curl"].contains(&own_name.as_str());
        let mut selected = Vec::new();
        loop {
            self.blanks();
            if self.redirect(&mut cmd)? {
                continue;
            }
            match self.peek(0) {
                None | Some(';' | '\n' | '|' | ')' | '}') => break,
                Some('&') if self.is_next("&&") => break,
                Some('&' | '{' | '<') => return None,
                _ => {}
            }
            let given = self.argument()?;
            selected.extend(given.selected);
            for w in given.words {
                // Windows PowerShell gives these on without their quotes, or not at all.
                let lost = w.text.is_empty() || w.text.contains('"') || w.text.contains(char::is_whitespace) && w.text.ends_with('\\');
                let acts = !reads_once && w.text.contains(|c: char| "&|<>^%!".contains(c) || c.is_control());
                if lost || acts {
                    return None;
                }
                cmd.words.push(w);
            }
        }
        self.push_selected(cmd, selected)?;
        Some(Val::unknown(Kind::Text))
    }

    fn cmdlet(&mut self, known: &'static Cmdlet, piped: Option<Val>) -> Option<Val> {
        let mut given: HashMap<&'static str, Val> = HashMap::new();
        let mut flags: Vec<&'static str> = Vec::new();
        let mut order = known.order.iter();
        let mut cmd = Cmd { piped_in: piped.is_some(), ..Cmd::default() };
        let mut ran = false;
        // What the blocks of this command give, and not what the one around it gave before.
        let around = self.gives.take();
        loop {
            self.blanks();
            if self.redirect(&mut cmd)? {
                continue;
            }
            let c = match self.peek(0) {
                None | Some(';' | '\n' | '|' | ')' | '}') => break,
                Some('&') if self.is_next("&&") => break,
                Some(c) => c,
            };
            if c == '{' {
                self.block_for(known, piped.as_ref())?;
                ran = true;
                continue;
            }
            // After it nothing is an option any more, and the word itself is gone.
            if self.is_next("--") && self.peek(2).map_or(true, |c| " \t\n;|&(){},<>".contains(c)) {
                return None;
            }
            if c == '-' && self.peek(1).is_some_and(|c| c.is_ascii_alphabetic()) {
                self.pos += 1;
                let written = self.letters();
                let (option, takes_value) = known.option(&written)?;
                let joined = self.peek(0) == Some(':');
                self.pos += usize::from(joined);
                if !joined && !self.ends_word() {
                    return None;
                }
                if !takes_value {
                    // `-Confirm:$false`. A `-Recurse:$false` counts as `-Recurse`.
                    if joined {
                        self.name().filter(|value| value == "true" || value == "false")?;
                    }
                    flags.push(option);
                    continue;
                }
                self.blanks();
                if self.peek(0) == Some('{') {
                    self.block_for(known, piped.as_ref())?;
                    ran = true;
                    continue;
                }
                let value = self.argument()?;
                if given.insert(option, value).is_some() {
                    return None;
                }
                continue;
            }
            let value = self.argument()?;
            let place = loop {
                match order.next() {
                    Some(name) if given.contains_key(name) => {}
                    Some(name) => break Some(*name),
                    None => break None,
                }
            };
            match place {
                Some(name) => {
                    given.insert(name, value);
                }
                // `echo a b c`
                None if known.to == "echo" => given.entry("rest").or_insert_with(|| Val::of(Vec::new(), Kind::Other)).words.extend(value.words),
                None => return None,
            }
        }
        let gives = std::mem::replace(&mut self.gives, around);
        let of_blocks = gives.filter(|_| ran && known.names[0] == "foreach-object");
        let mut done = self.does(known, given, flags, piped, cmd, ran)?;
        if let Some((kind, selected)) = of_blocks {
            match kind {
                Kind::Text | Kind::Data => done = Val::unknown(kind),
                Kind::Found | Kind::Other => done.selected.extend(selected),
            }
        }
        self.vars.lists |= done.wide;
        Some(done)
    }

    /// `{ … }` as a word of a command that runs it for what comes through the pipe.
    fn block_for(&mut self, known: &Cmdlet, piped: Option<&Val>) -> Option<()> {
        if !known.blocks {
            return None;
        }
        let unknown = Val::unknown(Kind::Other);
        let moved = self.moved;
        self.each(piped.unwrap_or(&unknown), |line, one| line.with_item(one, Self::block))?;
        (moved == self.moved).then_some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn does(&mut self, known: &Cmdlet, given: HashMap<&'static str, Val>, flags: Vec<&'static str>, piped: Option<Val>, mut cmd: Cmd, ran: bool) -> Option<Val> {
        let has = |flag: &str| flags.contains(&flag);
        let path = ["path", "filepath", "literalpath"].iter().find_map(|name| given.get(name)).cloned();
        if given.contains_key("path") && given.contains_key("literalpath") {
            return None;
        }
        // Words that only the run knows name no file for certain, and a longer name before `:` is no
        // drive but the registry or the like.
        let known_place = |w: &Word| !w.dynamic && !w.text.is_empty() && !w.text.contains("::") && w.text.split_once(':').map_or(true, |(store, _)| store.len() == 1);
        // `lin[k]\\x` can be a link that leads out of the project.
        let in_folder = |w: &Word| w.text.rsplit_once(['/', '\\']).is_some_and(|(folder, _)| folder.contains('['));
        if ["path", "filepath"].iter().filter_map(|name| given.get(name)).any(|value| value.words.iter().any(in_folder)) {
            return None;
        }
        // Objects bring values for options along: `@{ Name = '..\\x' } | New-Item -Path src`.
        let brings_options = piped.as_ref().is_some_and(|piped| piped.kind != Kind::Text);
        let mut on = path.or_else(|| piped.clone().filter(|given| given.words.iter().all(|w| !w.dynamic) && matches!(given.kind, Kind::Found | Kind::Text)));
        let from_pipe = piped.is_some() && !["path", "filepath", "literalpath"].iter().any(|name| given.contains_key(name));
        let mut done = Val::unknown(Kind::Other);
        let (mut program, mut recursive) = (known.to, false);
        match known.to {
            "echo" => {
                // What only chooses or sorts leaves files as they are.
                let same = matches!(known.names[0], "where-object" | "sort-object" | "select-object") && !["property", "expandproperty", "excludeproperty"].iter().any(|name| given.contains_key(name) && known.names[0] == "select-object");
                let member = given.get("property").and_then(Val::text).map(str::to_ascii_lowercase);
                // `% Delete` calls what has that name.
                const READS: &[&str] = &["name", "fullname", "length", "basename", "extension", "lastwritetime", "line", "path", "linenumber", "count", "directory", "id", "version"];
                if known.names[0] == "foreach-object" && !ran && !member.as_deref().is_some_and(|name| READS.contains(&name)) {
                    return None;
                }
                // `% Name` and `select -ExpandProperty Name`
                let part = given.get("expandproperty").and_then(Val::text).map(str::to_ascii_lowercase).or(member.filter(|_| known.names[0] == "foreach-object"));
                let of_file = |names: &Val| names.words.iter().all(|w| !w.dynamic && !w.glob && !matches!(w.text.to_ascii_lowercase().as_str(), "path" | "fullname") && TEXTS.contains(&w.text.to_ascii_lowercase().as_str()));
                let made = match (known.names[0], &part) {
                    ("foreach-object" | "select-object", Some(part)) if matches!(part.as_str(), "fullname" | "path") && piped.as_ref().is_some_and(|piped| piped.kind == Kind::Found) => piped.clone(),
                    ("foreach-object" | "select-object", Some(part)) if TEXTS.contains(&part.as_str()) && !self.tables => Some(Val::unknown(Kind::Text)),
                    // Of a real file only its name is left.
                    ("select-object", None) if piped.as_ref().is_some_and(|piped| piped.kind == Kind::Found) && given.get("property").is_some_and(of_file) && !self.tables => Some(Val::unknown(Kind::Text)),
                    ("out-string" | "convertto-json" | "split-path", _) => Some(Val::unknown(Kind::Text)),
                    ("convertfrom-json", _) => Some(Val::unknown(Kind::Data)),
                    ("write-output", _) if given.values().all(|value| value.kind == Kind::Text) && piped.is_none() => Some(Val::unknown(Kind::Text)),
                    _ => None,
                };
                let names: Vec<&str> = known.order.iter().chain(known.values).copied().chain(["rest"]).filter(|name| given.contains_key(name)).collect();
                cmd.words = as_program("echo", false, names.iter().flat_map(|name| given[name].words.clone()).collect());
                self.push(cmd)?;
                return Some(match (same, piped) {
                    (true, Some(piped)) => piped,
                    (_, Some(piped)) if made.is_none() && known.names[0] == "select-object" => Val { selected: piped.selected, ..done },
                    _ => made.unwrap_or(done),
                });
            }
            "popd" => {
                self.push(Cmd { words: vec![word("popd")], ..cmd }).filter(|_| self.blocks == 0 && self.brackets == 0)?;
                return Some(done);
            }
            "join" => {
                if brings_options {
                    return None;
                }
                let part = |name: &str| given.get(name).and_then(Val::text);
                self.push(Cmd { words: as_program("echo", false, Vec::new()), ..cmd })?;
                return Some(match (part("path"), part("childpath")) {
                    (Some(folder), Some(file)) => Val::of(vec![Word { quoted: true, ..word(&format!("{}/{}", folder.trim_end_matches(['/', '\\']), file.trim_start_matches(['/', '\\']))) }], Kind::Text),
                    _ => Val::of(vec![Word { dynamic: true, ..word(&["path", "childpath"].iter().filter_map(|name| given.get(name)).flat_map(|v| &v.words).map(|w| w.text.as_str()).collect::<Vec<_>>().join("/")) }], Kind::Text),
                });
            }
            "ls" if known.names[0] == "get-childitem" => {
                if from_pipe && on.is_none() {
                    return None;
                }
                let filter = given.get("filter").map(|v| v.text().filter(|text| !text.contains(['/', '\\'])).map(str::to_string)).map_or(Some("*".to_string()), |f| f)?;
                let folders = on.as_ref().map(|on| on.words.clone()).unwrap_or_default();
                let filters: Vec<String> = match given.get("include") {
                    Some(include) if filter == "*" && include.words.iter().all(|w| !w.dynamic && is_narrow(w)) => include.words.iter().map(|w| w.text.clone()).collect(),
                    _ => vec![filter],
                };
                let deep = has("recurse") || given.contains_key("depth") || on.as_ref().is_some_and(|on| on.deep);
                let below = |w: &Word| if w.glob { vec![w.clone()] } else { filters.iter().map(|filter| Word { glob: true, text: format!("{}/{filter}", w.text.trim_end_matches(['/', '\\'])), ..w.clone() }).collect() };
                let found: Vec<Word> = if folders.is_empty() { filters.iter().map(|filter| Word { glob: true, ..word(filter) }).collect() } else { folders.iter().flat_map(below).collect() };
                let selected = selected_of(&folders, &filters, deep);
                // Of a file that is named itself, the filter says nothing.
                let is_secret = folders.iter().any(|w| is_secret_path(&w.text));
                let left_open = given.contains_key("include") && filters.iter().any(|filter| filter == "*");
                done = Val { wide: is_secret || left_open || !found.iter().all(is_narrow), deep, selected, ..Val::of(found, Kind::Found) };
            }
            "ls" | "cat" => {
                let on = on.as_ref()?;
                if known.to == "cat" && on.kind == Kind::Found && on.wide {
                    return None;
                }
                done = match known.names[0] {
                    "get-item" | "resolve-path" => {
                        let selected = if on.selected.is_empty() { selected_items(&on.words) } else { on.selected.clone() };
                        Val { wide: on.words.iter().any(|w| w.glob && !is_narrow(w) || is_secret_path(&w.text)), deep: on.deep, selected, ..Val::of(on.words.clone(), Kind::Found) }
                    }
                    "get-content" => Val::unknown(Kind::Text),
                    "import-csv" => Val::unknown(Kind::Data),
                    _ => done,
                };
            }
            "grep" => {
                let kind = piped.as_ref().filter(|_| from_pipe).map(|piped| piped.kind);
                // Such an object can be a file, or name one with its `Path`.
                if kind == Some(Kind::Data) || kind == Some(Kind::Other) && self.vars.lists {
                    return None;
                }
                if kind.is_some_and(|kind| kind != Kind::Found) {
                    // It looks through the text that comes through the pipe.
                    on = None;
                } else if on.as_ref().is_some_and(|on| on.wide) || !from_pipe && on.is_none() {
                    return None;
                }
            }
            "tee" => {
                // What comes through the pipe is what it writes.
                if from_pipe || on.as_ref()?.words.len() != 1 {
                    return None;
                }
            }
            "mkdir" => {
                let item = given.get("itemtype").map_or(Some("file"), Val::text)?.to_ascii_lowercase();
                program = match item.as_str() {
                    _ if known.names[0] == "mkdir" => "mkdir",
                    "directory" => "mkdir",
                    "file" => "tee",
                    _ => return None,
                };
                if let Some(name) = given.get("name") {
                    let folder = on.as_ref().map_or(Some("."), Val::text)?;
                    on = Some(Val::of(vec![word(&format!("{folder}/{}", name.text()?))], Kind::Text));
                }
                if from_pipe || brings_options {
                    return None;
                }
            }
            "rename" => {
                let (from, to) = (on.as_ref()?.text()?, given.get("newname")?.text()?);
                if to.contains(['/', '\\', ':']) || from_pipe {
                    return None;
                }
                let folder = from.rsplit_once(['/', '\\']).map_or(String::new(), |(folder, _)| format!("{folder}/"));
                (program, on) = ("mv", Some(Val::of(vec![word(from), word(&format!("{folder}{to}"))], Kind::Text)));
            }
            "cp" | "mv" => {
                let to = given.get("destination").filter(|to| to.words.len() == 1)?;
                if known.to == "cp" && on.as_ref()?.wide {
                    return None;
                }
                on.as_mut()?.words.extend(to.words.clone());
                recursive = has("recurse") && known.to == "cp";
            }
            "rm" => {
                let on = on.as_ref()?;
                recursive = has("recurse") || on.deep && on.wide;
            }
            "cd" => {
                // One in a block or in brackets can move what comes after it, or not.
                if self.blocks > 0 || self.brackets > 0 || cmd.piped_in || on.as_ref()?.words.len() != 1 {
                    return None;
                }
                self.moved = true;
            }
            _ => return None,
        }
        let mut selected = match known.to {
            "cat" | "cp" => on.as_ref().map(|on| on.selected.clone()).unwrap_or_default(),
            "grep" => if from_pipe { piped.as_ref() } else { on.as_ref() }.map(|v| v.selected.clone()).unwrap_or_default(),
            "tee" | "rename" | "mv" | "rm" => on.as_ref().map(|on| as_writes(&on.selected)).unwrap_or_default(),
            _ => Vec::new(),
        };
        if matches!(known.to, "cp" | "mv") {
            if let Some(to) = given.get("destination") {
                selected.extend(as_writes(&to.selected));
            }
        }
        let words = on.map(|on| on.words).unwrap_or_default();
        if !words.iter().all(known_place) {
            return None;
        }
        cmd.words = as_program(program, recursive, words);
        if known.to == "grep" {
            cmd.words.splice(1..1, [word("-e"), word("")]);
        }
        self.push_selected(cmd, selected)?;
        Some(done)
    }
}

fn as_writes(selected: &[Selected]) -> Vec<Selected> {
    selected.iter().map(|sel| Selected { writes: true, ..sel.clone() }).collect()
}

fn recursive_pattern(pattern: &str) -> String {
    match pattern.rsplit_once('/') {
        Some((folder, _)) if folder == "**" || folder.ends_with("/**") => pattern.to_string(),
        Some((folder, name)) => format!("{folder}/**/{name}"),
        None => format!("**/{pattern}"),
    }
}

fn selected_of(folders: &[Word], filters: &[String], deep: bool) -> Vec<Selected> {
    if folders.is_empty() {
        return filters
            .iter()
            .map(|filter| Selected { root: None, direct: filter.clone(), recursive: deep.then(|| format!("**/{filter}")), writes: false })
            .collect();
    }
    let mut out = Vec::new();
    for w in folders {
        let text = w.text.replace('\\', "/");
        if w.glob {
            out.push(Selected { root: None, recursive: deep.then(|| recursive_pattern(&text)), direct: text, writes: false });
        } else {
            let base = text.trim_end_matches('/');
            let root = (!base.is_empty()).then(|| base.to_string());
            for filter in filters {
                out.push(Selected { root: root.clone(), direct: format!("{base}/{filter}"), recursive: deep.then(|| format!("{base}/**/{filter}")), writes: false });
            }
        }
    }
    out
}

fn selected_items(words: &[Word]) -> Vec<Selected> {
    words
        .iter()
        .map(|w| {
            let text = w.text.replace('\\', "/");
            Selected { root: (!w.glob).then(|| text.clone()), direct: text, recursive: None, writes: false }
        })
        .collect()
}

/// What two values are together.
fn both(one: Kind, other: Kind) -> Kind {
    if one == other { one } else { Kind::Other }
}

/// Puts a value into the middle of a text.
fn put(w: &mut Word, given: &Val) {
    let one = match &given.words[..] {
        [one] => one.clone(),
        _ => Word { dynamic: true, ..word("$") },
    };
    if w.text.is_empty() && !w.dynamic {
        w.variable = one.variable;
    }
    w.names.extend(given.words.iter().flat_map(|w| w.names.iter().cloned()));
    w.text.push_str(&one.text);
    w.dynamic |= one.dynamic;
    w.glob |= one.glob;
}

/// Whether a pattern takes only files with an ending that says that no passwords are in them.
fn is_narrow(w: &Word) -> bool {
    let last = w.text.rsplit(['/', '\\']).next().unwrap_or("");
    let Some((name, ending)) = last.rsplit_once('.') else { return false };
    let plain = !ending.is_empty() && ending.chars().all(|c| c.is_ascii_alphanumeric());
    // Windows also goes by the short name of a file, and that of `.env.local` ends in `.LOC`.
    let short = ending.len() == 3 && ["local", "production", "development", "staging", "test"].iter().any(|long| long.starts_with(&ending.to_ascii_lowercase()));
    plain && !short && !ending.eq_ignore_ascii_case("env") && !is_secret_path(&format!("x.{ending}")) && !name.trim_matches('*').contains(['*', '?', '[']) && !is_secret_path(last)
}

/// A command of PowerShell that Eva knows with its options.
struct Cmdlet {
    names: &'static [&'static str],
    /// What it is in the other rules.
    to: &'static str,
    /// The options that words without a name belong to.
    order: &'static [&'static str],
    /// Other options with a value.
    values: &'static [&'static str],
    flags: &'static [&'static str],
    /// It runs `{ … }`.
    blocks: bool,
}

impl Cmdlet {
    /// The option that is written like this, and whether a value follows it. PowerShell takes the
    /// beginning of a name for the name.
    fn option(&self, written: &str) -> Option<(&'static str, bool)> {
        const SHORT: &[(&str, &str)] = &[("r", "recurse"), ("s", "recurse"), ("fo", "force"), ("f", "force"), ("ea", "erroraction"), ("wa", "warningaction"), ("i", "inputobject"), ("vb", "verbose"), ("ad", "directory"), ("af", "file"), ("ah", "hidden"), ("type", "itemtype"), ("first", "totalcount"), ("head", "totalcount"), ("last", "tail"), ("wi", "whatif"), ("h", "hidden"), ("m", "milliseconds"), ("nti", "notypeinformation"), ("encoding", "encoding")];
        const EVERY: &[(&str, bool)] = &[("erroraction", true), ("warningaction", true), ("informationaction", true), ("verbose", false), ("whatif", false), ("confirm", false)];
        let named = self.order.iter().chain(self.values).map(|name| (*name, true)).chain(self.flags.iter().map(|name| (*name, false))).chain(EVERY.iter().copied());
        let all: Vec<(&'static str, bool)> = named.collect();
        let exact = |name: &str| all.iter().find(|(known, _)| *known == name).copied();
        let short = || SHORT.iter().find(|(name, _)| *name == written).and_then(|(_, name)| exact(name));
        let begins = || {
            let mut fits = all.iter().filter(|(known, _)| written.len() > 2 && known.starts_with(written));
            fits.next().copied().filter(|_| fits.next().is_none())
        };
        exact(written).or_else(short).or_else(begins)
    }
}

const fn of(names: &'static [&'static str], to: &'static str, order: &'static [&'static str], values: &'static [&'static str], flags: &'static [&'static str]) -> Cmdlet {
    Cmdlet { names, to, order, values, flags, blocks: false }
}

const fn runs(names: &'static [&'static str], order: &'static [&'static str], values: &'static [&'static str], flags: &'static [&'static str]) -> Cmdlet {
    Cmdlet { names, to: "echo", order, values, flags, blocks: true }
}

#[rustfmt::skip]
const CMDLETS: &[Cmdlet] = &[
    of(&["get-childitem", "gci", "ls", "dir"], "ls", &["path", "filter"], &["literalpath", "include", "exclude", "depth", "attributes"], &["recurse", "file", "directory", "name", "force", "hidden", "readonly", "system"]),
    of(&["get-item", "gi"], "ls", &["path"], &["literalpath", "exclude"], &["force"]),
    of(&["test-path"], "ls", &["path"], &["literalpath", "pathtype"], &["isvalid"]),
    of(&["resolve-path", "rvpa"], "ls", &["path"], &["literalpath"], &["relative"]),
    of(&["get-content", "gc", "cat", "type"], "cat", &["path"], &["literalpath", "totalcount", "tail", "encoding", "readcount", "delimiter"], &["raw", "force"]),
    of(&["get-filehash"], "cat", &["path"], &["literalpath", "algorithm"], &[]),
    of(&["import-csv", "ipcsv"], "cat", &["path", "delimiter"], &["literalpath", "header", "encoding"], &["useculture"]),
    of(&["format-hex", "fhx"], "cat", &["path"], &["literalpath", "count", "offset"], &[]),
    of(&["select-string", "sls"], "grep", &["pattern", "path"], &["literalpath", "context", "encoding", "include", "exclude", "culture"], &["simplematch", "casesensitive", "quiet", "list", "notmatch", "allmatches", "noemphasis", "raw"]),
    of(&["set-content", "add-content", "ac"], "tee", &["path", "value"], &["literalpath", "encoding"], &["nonewline", "force", "passthru"]),
    of(&["out-file"], "tee", &["filepath", "encoding"], &["literalpath", "width", "inputobject"], &["append", "force", "noclobber", "nonewline"]),
    of(&["tee-object", "tee"], "tee", &["filepath"], &["literalpath", "inputobject", "encoding"], &["append"]),
    of(&["clear-content", "clc"], "tee", &["path"], &["literalpath"], &["force"]),
    of(&["export-csv", "epcsv"], "tee", &["path", "delimiter"], &["literalpath", "encoding", "inputobject"], &["notypeinformation", "append", "force", "useculture", "noclobber"]),
    of(&["new-item", "ni"], "mkdir", &["path"], &["itemtype", "value", "name"], &["force"]),
    of(&["mkdir", "md"], "mkdir", &["path"], &["name"], &["force"]),
    of(&["copy-item", "cpi", "cp", "copy"], "cp", &["path", "destination"], &["literalpath", "filter", "include", "exclude"], &["recurse", "container", "force", "passthru"]),
    of(&["move-item", "mi", "mv", "move"], "mv", &["path", "destination"], &["literalpath", "filter", "include", "exclude"], &["force", "passthru"]),
    of(&["rename-item", "rni", "ren"], "rename", &["path", "newname"], &["literalpath"], &["force", "passthru"]),
    of(&["remove-item", "ri", "rm", "del", "erase", "rd", "rmdir"], "rm", &["path"], &["literalpath", "filter", "include", "exclude"], &["recurse", "force"]),
    of(&["set-location", "sl", "cd", "chdir"], "cd", &["path"], &["literalpath"], &["passthru"]),
    of(&["push-location", "pushd"], "cd", &["path"], &["literalpath"], &["passthru"]),
    of(&["pop-location", "popd"], "popd", &[], &[], &["passthru"]),
    of(&["join-path"], "join", &["path", "childpath"], &[], &[]),
    of(&["split-path"], "echo", &["path"], &["literalpath"], &["parent", "leaf", "leafbase", "extension", "isabsolute", "noqualifier", "qualifier"]),
    of(&["write-output", "write", "echo"], "echo", &["inputobject"], &[], &["noenumerate"]),
    of(&["write-host"], "echo", &["object"], &["foregroundcolor", "backgroundcolor", "separator"], &["nonewline"]),
    of(&["write-error", "write-warning", "write-verbose", "write-information", "write-debug"], "echo", &["message"], &["category"], &[]),
    of(&["out-null", "out-default", "clear-host", "cls", "get-location", "gl", "pwd", "get-host", "get-culture", "get-timezone", "get-uptime"], "echo", &[], &["inputobject"], &[]),
    of(&["out-string"], "echo", &["stream"], &["width", "inputobject"], &["nonewline"]),
    of(&["out-host", "oh"], "echo", &[], &["inputobject"], &[]),
    runs(&["foreach-object", "%", "foreach"], &["property"], &["process", "begin", "end", "inputobject"], &[]),
    runs(&["where-object", "where", "?"], &["property", "value"], &["filterscript", "eq", "ne", "gt", "ge", "lt", "le", "like", "notlike", "match", "notmatch", "contains", "notcontains", "in", "notin", "inputobject"], &["not"]),
    runs(&["select-object", "select"], &["property"], &["totalcount", "tail", "skip", "skiplast", "expandproperty", "excludeproperty", "index", "inputobject"], &["unique"]),
    runs(&["sort-object", "sort"], &["property"], &["top", "bottom", "culture", "inputobject"], &["descending", "unique", "casesensitive", "stable"]),
    runs(&["group-object", "group"], &["property"], &["inputobject"], &["noelement", "ashashtable", "asstring"]),
    runs(&["measure-object", "measure"], &["property"], &["inputobject"], &["line", "word", "character", "sum", "average", "maximum", "minimum", "allstats", "ignorewhitespace"]),
    runs(&["measure-command"], &["expression"], &["inputobject"], &[]),
    runs(&["format-table", "ft", "format-list", "fl", "format-wide", "fw"], &["property"], &["groupby", "inputobject", "column"], &["autosize", "wrap", "hidetableheaders", "force"]),
    of(&["compare-object", "compare", "diff"], "echo", &["referenceobject", "differenceobject"], &["property", "syncwindow", "culture"], &["includeequal", "excludedifferent", "passthru", "casesensitive"]),
    of(&["get-unique", "gu"], "echo", &[], &["inputobject"], &["asstring", "ontype"]),
    of(&["get-date"], "echo", &["date"], &["format", "uformat", "year", "month", "day", "hour", "minute", "second"], &["asutc"]),
    of(&["get-command", "gcm"], "echo", &["name"], &["commandtype", "module", "verb", "noun"], &["all", "syntax"]),
    of(&["get-process", "gps", "ps"], "echo", &["name"], &["id"], &["includeusername"]),
    of(&["get-service", "get-alias", "gal", "get-module", "gmo", "get-psdrive", "get-random"], "echo", &["name"], &["maximum", "minimum"], &["listavailable"]),
    of(&["get-member", "gm"], "echo", &["name"], &["membertype", "inputobject"], &["static", "force"]),
    of(&["get-nettcpconnection"], "echo", &["localaddress", "localport"], &["state", "remoteport", "remoteaddress", "owningprocess"], &[]),
    of(&["convertto-json", "convertto-csv"], "echo", &["inputobject"], &["depth", "delimiter"], &["compress", "asarray", "notypeinformation"]),
    of(&["convertfrom-json", "convertfrom-csv", "convertfrom-stringdata"], "echo", &["inputobject"], &["depth", "delimiter", "header"], &["ashashtable", "noenumerate"]),
    of(&["new-timespan"], "echo", &["start", "end"], &["days", "hours", "minutes", "seconds"], &[]),
    of(&["start-sleep", "sleep"], "echo", &["seconds"], &["milliseconds"], &[]),
];

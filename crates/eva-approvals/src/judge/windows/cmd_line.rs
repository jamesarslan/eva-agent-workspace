//! Reads a line for `cmd` the way `cmd` does, and gives up on everything that could mean more than
//! it says. What comes out is all that the line runs.
//!
//! `cmd` puts the values of `%NAME%` into the whole line first, and only then looks for `&`, `|` and
//! quotes. It reads both sides of a pipe a second time, and so does a file with commands with what
//! it is given. So a `^` counts only where the text is printed and nothing reads it again.
use super::{in_cmd, put_variable, word, Step, OF_CMD, STARTS};
use crate::judge::{Cmd, Redirect, RedirectKind, Word};

/// All that a line runs, or `None` when Eva cannot say it for certain. In a `fresh` line nothing
/// before it could give a variable a value, so `%NAME%` holds what it holds for Eva. `folder` is
/// where it runs.
pub(super) fn read(text: &str, fresh: bool, folder: &str) -> Option<Vec<Step>> {
    let text = text.trim();
    if text.chars().any(|c| c.is_control() && c != '\t') {
        return None;
    }
    let signs = with_values(text, fresh, folder)?;
    let mut line = Line { signs, pos: 0, out: Vec::new(), open: 0, loops: Vec::new(), always: true, after_and: false, pipes: false, carets: false };
    line.sequence()?;
    // In a pipe `cd` and `set` change nothing for what follows.
    let moves = |step: &Step| step.cmd.words.first().is_some_and(|w| w.is("cd") || w.is("popd") || w.is("export"));
    let ends = line.pos == line.signs.len() && !(line.pipes && (line.carets || line.out.iter().any(moves)));
    (ends && !line.out.is_empty()).then_some(line.out)
}

#[derive(Clone, PartialEq)]
enum Sign {
    Is(char),
    /// The value of a variable, and whether it is whole (not cut with `:~`). It holds no sign that
    /// `cmd` would act on.
    Value(String, bool),
    /// A name in `%` that has no value, so it stays as it is.
    NoValue,
}

/// Variables that `cmd` fills by itself.
const FILLED: &[&str] = &["CD", "DATE", "TIME", "RANDOM", "ERRORLEVEL", "CMDEXTVERSION", "HIGHESTNUMANODENUMBER", "__CD__", "__APPDIR__"];

fn with_values(text: &str, fresh: bool, folder: &str) -> Option<Vec<Sign>> {
    let chars: Vec<char> = text.chars().collect();
    let mut signs = Vec::new();
    let mut at = 0;
    while let Some(c) = chars.get(at) {
        let rest = &chars[at + 1..];
        let Some(length) = rest.iter().position(|c| *c == '%').filter(|length| *c == '%' && *length > 0) else {
            signs.push(Sign::Is(*c));
            at += 1;
            continue;
        };
        let inside: String = rest[..length].iter().collect();
        let (name, part) = inside.split_once(':').map_or((inside.as_str(), None), |(name, part)| (name, Some(part)));
        let simple = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "_()".contains(c));
        let filled = FILLED.iter().any(|known| name.eq_ignore_ascii_case(known));
        // The first holds the line itself. `%=ExitCodeAscii%` can be a `&`, and no list of variables
        // names it.
        if name.eq_ignore_ascii_case("CMDCMDLINE") || name.starts_with('=') || simple && !fresh {
            return None;
        }
        let value = if filled { Some(folder.to_string()) } else { std::env::var_os(name).filter(|_| !name.is_empty()).map(|value| value.to_string_lossy().into_owned()) };
        let Some(value) = value else {
            if simple {
                signs.push(Sign::NoValue);
            }
            signs.push(Sign::Is('%'));
            at += 1;
            continue;
        };
        // `%X:a=b%` puts in what it likes, `%X:~0,3%` only cuts.
        let cuts = part.map_or(true, |part| part.strip_prefix('~').is_some_and(|part| part.chars().all(|c| c.is_ascii_digit() || matches!(c, '-' | ','))));
        let acts = |c: char| "\"&|<>^%!".contains(c) || c.is_control() || matches!(c, '(' | ')') && text.contains('(');
        if !simple || !cuts || value.contains(acts) {
            return None;
        }
        signs.push(Sign::Value(name.to_string(), part.is_none()));
        at += length + 2;
    }
    Some(signs)
}

struct Line {
    signs: Vec<Sign>,
    pos: usize,
    out: Vec<Step>,
    /// How many `(` are open.
    open: usize,
    /// The variables of the loops around this place, each with what it stands for now.
    loops: Vec<(char, Option<Word>)>,
    /// Nothing so far decides whether the next command runs.
    always: bool,
    /// `&&` stands right before the next command.
    after_and: bool,
    pipes: bool,
    carets: bool,
}

/// How many times a loop goes round for what stands in its brackets.
const ROUNDS: usize = 16;
/// How many commands Eva looks at in one line. Loops in loops make many out of few.
const COMMANDS: usize = 400;

/// What a word was made of.
#[derive(Default)]
struct Token {
    word: Word,
    /// A quote stands in its middle.
    joined: bool,
    caret: bool,
}

impl Line {
    fn peek(&self, ahead: usize) -> Option<char> {
        match self.signs.get(self.pos + ahead) {
            Some(Sign::Is(c)) => Some(*c),
            _ => None,
        }
    }

    fn blanks(&mut self) {
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.pos += 1;
        }
    }

    /// Whether the next word is this one. Then it is passed.
    fn takes(&mut self, text: &str) -> bool {
        self.blanks();
        let length = text.chars().count();
        let same = text.chars().enumerate().all(|(i, c)| self.peek(i).is_some_and(|found| found.eq_ignore_ascii_case(&c)));
        let ends = self.pos + length >= self.signs.len() || matches!(self.peek(length), Some(' ' | '\t' | '('));
        if same && ends {
            self.pos += length;
        }
        same && ends
    }

    /// Commands up to the end of the line or of the block.
    fn sequence(&mut self) -> Option<()> {
        let mut piped = false;
        loop {
            self.blanks();
            self.command(piped)?;
            self.blanks();
            piped = false;
            let doubled = self.peek(0) == self.peek(1);
            match self.peek(0) {
                None if self.pos == self.signs.len() => return Some(()),
                Some(')') if self.open > 0 => return Some(()),
                Some('&' | '|') if doubled => {
                    self.always = false;
                    self.after_and = self.peek(0) == Some('&');
                    self.pos += 2;
                }
                Some('&') => {
                    self.pos += 1;
                    self.blanks();
                    if self.pos == self.signs.len() {
                        return Some(());
                    }
                }
                Some('|') => {
                    (piped, self.pipes) = (true, true);
                    self.pos += 1;
                }
                _ => return None,
            }
        }
    }

    fn command(&mut self, piped_in: bool) -> Option<()> {
        if self.peek(0) == Some('@') {
            self.pos += 1;
            self.blanks();
        }
        if self.peek(0) == Some('(') {
            return self.block();
        }
        if self.takes("if") {
            return self.condition();
        }
        if self.takes("for") {
            return self.goes_through();
        }
        self.simple(piped_in)
    }

    /// `( … )`, with what may be written to a file after it.
    fn block(&mut self) -> Option<()> {
        self.pos += 1;
        self.open += 1;
        let from = self.out.len();
        self.sequence()?;
        self.open -= 1;
        self.pos += 1;
        let mut after = Cmd::default();
        self.blanks();
        while self.redirect(&mut after)? {
            self.blanks();
        }
        if !after.redirects.is_empty() {
            // These files are opened before the block runs, in the folder where it begins.
            let moves = |step: &Step| step.cmd.words.first().is_some_and(|w| w.is("cd") || w.is("popd"));
            if self.out[from..].iter().any(moves) {
                return None;
            }
            self.push(after)?;
        }
        Some(())
    }

    fn condition(&mut self) -> Option<()> {
        self.always = false;
        self.takes("/i");
        self.takes("not");
        self.takes("/i");
        let mut asks = vec![word("test")];
        if self.takes("exist") {
            // As `Test-Path` does.
            let file = self.value()?;
            asks = vec![word("ls"), Word { text: file.text.replace('\\', "/"), ..file }];
        } else if self.takes("defined") || self.takes("errorlevel") {
            asks.push(self.value()?);
        } else {
            asks.push(self.value()?);
            self.blanks();
            if self.peek(0) == Some('=') && self.peek(1) == Some('=') {
                self.pos += 2;
            } else if !["equ", "neq", "lss", "leq", "gtr", "geq"].iter().any(|sign| self.takes(sign)) {
                return None;
            }
            asks.push(self.value()?);
        }
        self.push(Cmd { words: asks, ..Cmd::default() })?;
        self.blanks();
        if self.peek(0) != Some('(') {
            // All that follows belongs to it.
            return self.sequence();
        }
        self.block()?;
        if self.takes("else") { self.sequence() } else { Some(()) }
    }

    /// One side of a comparison, or the file that a condition asks for.
    fn value(&mut self) -> Option<Word> {
        self.blanks();
        let token = self.token(true)?;
        (!token.caret && (token.word.quoted || !token.word.text.is_empty())).then_some(token.word)
    }

    /// `for %x in (…) do …`, also with `/d`, `/r folder` and `/l`. What a command or a file gives,
    /// as `/f` does, nobody knows before.
    fn goes_through(&mut self) -> Option<()> {
        self.always = false;
        let counts = self.takes("/l");
        let below = !counts && self.takes("/r");
        self.takes("/d");
        self.blanks();
        let mut root = None;
        if below && self.peek(0) != Some('%') {
            root = Some(self.value()?);
            self.blanks();
        }
        let name = self.peek(1).filter(|name| self.peek(0) == Some('%') && name.is_ascii_alphabetic())?;
        self.pos += 2;
        // In a pipe the value of the outer loop would go into the inner one.
        let twice = self.loops.iter().any(|(known, _)| *known == name);
        if twice || !self.takes("in") {
            return None;
        }
        self.blanks();
        if self.peek(0) != Some('(') {
            return None;
        }
        self.pos += 1;
        self.open += 1;
        let mut set = Vec::new();
        loop {
            while matches!(self.peek(0), Some(' ' | '\t' | ',' | ';')) {
                self.pos += 1;
            }
            if self.peek(0) == Some(')') {
                break;
            }
            let token = self.token(true)?;
            if token.caret || token.word.text.is_empty() {
                return None;
            }
            set.push(token.word);
        }
        self.pos += 1;
        self.open -= 1;
        if !self.takes("do") {
            return None;
        }
        if counts {
            set = vec![word("1")];
        }
        if let Some(root) = root {
            set.iter_mut().for_each(|w| *w = Word { text: format!("{}/{}", root.text, w.text), dynamic: root.dynamic || w.dynamic, ..w.clone() });
        }
        if set.is_empty() || set.len() > ROUNDS {
            return None;
        }
        // Of these nobody knows how often the loop goes round.
        let goes_on = counts || below || set.iter().any(|w| w.glob || w.dynamic);
        let (from, first) = (self.pos, self.out.len());
        for value in set {
            self.pos = from;
            self.loops.push((name, Some(value)));
            self.sequence()?;
            self.loops.pop();
        }
        if goes_on { again(&mut self.out, first).filter(|_| self.out.len() < COMMANDS) } else { Some(()) }
    }

    fn push(&mut self, cmd: Cmd) -> Option<()> {
        let mut cmd = cmd;
        if let Some(first) = cmd.words.first_mut() {
            // The words of bash, such as `if`, mean nothing here.
            first.quoted = true;
        }
        self.out.push(Step { after_and: std::mem::take(&mut self.after_and), ..Step::new(cmd, self.always) });
        (self.out.len() < COMMANDS).then_some(())
    }

    fn simple(&mut self, piped_in: bool) -> Option<()> {
        let mut cmd = Cmd { piped_in, ..Cmd::default() };
        while self.redirect(&mut cmd)? {
            self.blanks();
        }
        let first = self.token(true)?;
        let mut name = first.word;
        if first.joined || first.caret || name.text.is_empty() || name.dynamic || !name.quoted && self.at_quote_or_bracket() {
            return None;
        }
        let mut rest: Vec<Word> = Vec::new();
        let mut inner = false;
        if !name.quoted {
            // `cd..`, `echo.` and `rd/s` are the command and its first word.
            if let Some(at) = name.text.find(|c: char| !c.is_ascii_alphanumeric()).filter(|at| OF_CMD.contains(&name.text[..*at].to_ascii_lowercase().as_str())) {
                let glued = name.text.split_off(at);
                let own = name.text.to_ascii_lowercase();
                let is_folder = matches!(own.as_str(), "cd" | "chdir" | "dir" | "md" | "mkdir" | "rd" | "rmdir");
                match glued.chars().next() {
                    Some('/') if own != "echo" => rest.push(word(&glued)),
                    // `echo\..\x.cmd` and `dir\..\x.cmd` start a program.
                    Some('\\' | '.') if is_folder && glued.chars().all(|c| matches!(c, '\\' | '.')) => rest.push(word(&glued)),
                    // `echo.hi` prints `hi`, but `echo.cmd` can be a file.
                    Some('/' | '\\') => return None,
                    _ if own == "echo" && !glued.contains(['/', '\\']) && !STARTS.contains(&glued.trim_start_matches('.').to_ascii_lowercase().as_str()) => {}
                    _ => return None,
                }
            }
            inner = OF_CMD.contains(&name.text.to_ascii_lowercase().as_str());
            // Without quotes `tools/build` is the program `tools`.
            if name.text.contains('/') {
                return None;
            }
        }
        let prints = inner && name.text.eq_ignore_ascii_case("echo");
        // `find` splits its line at the quotes, also inside a word: `..\a.txt"x"` is a file and a text.
        let at_quotes = !inner && crate::readable::bare_name(&name.text) == "find";
        // `cd` takes the rest of the line as one name. `cd src;` and `cd src /d` find no folder, and
        // the next command would then run one folder higher than it seems.
        let moves = inner && matches!(name.text.to_ascii_lowercase().as_str(), "cd" | "chdir" | "pushd");
        let deletes = inner && matches!(name.text.to_ascii_lowercase().as_str(), "rd" | "rmdir" | "del" | "erase");
        loop {
            self.blanks();
            if self.redirect(&mut cmd)? {
                continue;
            }
            match self.peek(0) {
                None if self.pos == self.signs.len() => break,
                Some('&' | '|') => break,
                Some(')') if self.open > 0 => break,
                Some(',' | ';' | '=') if moves => return None,
                Some(',' | ';' | '=') if inner => {
                    self.pos += 1;
                    continue;
                }
                _ => {}
            }
            let token = self.token(inner)?;
            // `cd a b` is one name with all the blanks between its words, so Eva asks for quotes.
            let second = moves && rest.iter().any(|w: &Word| !w.text.starts_with('/'));
            if (at_quotes || moves) && token.joined || second {
                return None;
            }
            if token.caret {
                self.carets = true;
                if !prints {
                    return None;
                }
            }
            // `rd src/s/q` and `rd "src"/s/q` are a folder and two options.
            let switch = deletes.then(|| token.word.text.char_indices().find(|(at, c)| *c == '/' && *at > 0)).flatten();
            match switch {
                Some(_) if token.word.quoted || token.word.dynamic || token.word.text.starts_with('/') && token.joined => return None,
                Some((at, _)) if !token.word.text.starts_with('/') => {
                    let mut file = token.word;
                    let switches = word(&file.text.split_off(at));
                    rest.extend([file, switches]);
                }
                _ => rest.push(token.word),
            }
        }
        // `call x` starts `x`.
        let started = if inner && name.text.eq_ignore_ascii_case("call") { rest.first().cloned() } else { Some(name.clone()).filter(|_| !inner) };
        cmd.words = words_of(&name, inner, rest)?;
        self.push(cmd)?;
        if let Some(step) = self.out.last_mut() {
            step.started = started;
        }
        Some(())
    }

    /// Whether the word that was just read goes on in a way that `cmd` and Eva may read differently.
    fn at_quote_or_bracket(&self) -> bool {
        matches!(self.peek(0), Some('"' | '(' | ',' | ';' | '='))
    }

    /// At `>`, `>>`, `<`, `2>` or `2>&1`: takes it into the command. Says whether there was one.
    fn redirect(&mut self, cmd: &mut Cmd) -> Option<bool> {
        let number = usize::from(self.peek(0).is_some_and(|c| c.is_ascii_digit()) && matches!(self.peek(1), Some('<' | '>')));
        let kind = match self.peek(number) {
            Some('<') => RedirectKind::Read,
            Some('>') => RedirectKind::Write,
            _ => return Some(false),
        };
        self.pos += number + 1;
        if kind == RedirectKind::Write && self.peek(0) == Some('>') {
            self.pos += 1;
        }
        if self.peek(0) == Some('&') {
            let ends = matches!(self.peek(2), None | Some(' ' | '\t' | '&' | '|' | ')' | '>' | '<'));
            if !self.peek(1).is_some_and(|c| c.is_ascii_digit()) || !ends {
                return None;
            }
            self.pos += 2;
            return Some(true);
        }
        self.blanks();
        let token = self.token(true)?;
        if token.caret || token.word.text.is_empty() {
            return None;
        }
        let device = token.word.text.trim_end_matches(':').to_ascii_lowercase();
        let target = if matches!(device.as_str(), "nul" | "con") { word("/dev/null") } else { Word { text: token.word.text.replace('\\', "/"), ..token.word } };
        cmd.redirects.push(Redirect { kind, target });
        Some(true)
    }

    /// One word. `parts` says that `,`, `;` and `=` end it, as they do for the commands of `cmd`.
    fn token(&mut self, parts: bool) -> Option<Token> {
        let mut token = Token::default();
        let (from, mut quote, mut closed, mut before) = (self.pos, false, false, None);
        while let Some(sign) = self.signs.get(self.pos).cloned() {
            let c = match sign {
                Sign::Is(c) => c,
                Sign::Value(name, whole) => {
                    put_variable(&mut token.word, &name, whole);
                    self.pos += 1;
                    before = None;
                    continue;
                }
                Sign::NoValue => {
                    token.word.dynamic = true;
                    self.pos += 1;
                    continue;
                }
            };
            if c == '%' && self.loop_value(&mut token.word) {
                before = None;
                continue;
            }
            match c {
                '"' => {
                    // A program reads `\"` and `""` as a quote that belongs to the text.
                    if before == Some('\\') || quote && self.peek(1) == Some('"') {
                        return None;
                    }
                    token.joined |= !quote && self.pos > from || closed;
                    closed = quote;
                    quote = !quote;
                    token.word.quoted = true;
                }
                _ if quote => token.word.text.push(c),
                ' ' | '\t' | '&' | '|' | '<' | '>' => break,
                ',' | ';' | '=' if parts => break,
                ')' if self.open > 0 => break,
                '^' => {
                    self.pos += 1;
                    let Some(Sign::Is(next)) = self.signs.get(self.pos) else { return None };
                    token.word.text.push(*next);
                    token.caret = true;
                }
                '*' | '?' => {
                    token.word.glob = true;
                    token.word.text.push(c);
                }
                _ => token.word.text.push(c),
            }
            token.joined |= closed && c != '"';
            before = Some(c);
            self.pos += 1;
        }
        // Between quotes `*` still stands for names.
        token.word.glob |= token.word.text.contains(['*', '?']);
        (!quote && self.pos > from).then_some(token)
    }

    /// `%x` of a loop, or a part of it such as `%~nx`. That is a name that Eva does not know.
    fn loop_value(&mut self, w: &mut Word) -> bool {
        let of = |name: Option<char>| self.loops.iter().rev().find(|(known, _)| Some(*known) == name).map(|(_, value)| value.clone());
        if let Some(value) = of(self.peek(1)) {
            let value = value.unwrap_or_else(|| Word { dynamic: true, ..word("$") });
            w.text.push_str(&value.text);
            w.dynamic |= value.dynamic;
            self.pos += 2;
            return true;
        }
        if self.peek(1) != Some('~') {
            return false;
        }
        let letters = (2..12).take_while(|i| self.peek(*i).is_some_and(|c| c.is_ascii_alphabetic())).count();
        let known = (2..2 + letters).any(|i| of(self.peek(i)).is_some());
        if known {
            w.text.push('$');
            w.dynamic = true;
            self.pos += 2 + letters;
        }
        known
    }
}

/// Variables that decide which programs run and where things are.
const STEERS: &[&str] = &[
    "PATH", "PATHEXT", "COMSPEC", "PROMPT", "HOME", "USERPROFILE", "HOMEDRIVE", "HOMEPATH", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "SYSTEMROOT", "WINDIR",
    "SYSTEMDRIVE", "PROGRAMDATA", "PROGRAMFILES", "PSMODULEPATH", "NODE_OPTIONS", "PYTHONSTARTUP", "PYTHONPATH", "PERL5OPT", "PERL5DB", "RUBYOPT", "EDITOR",
    "VISUAL", "PAGER", "MANPAGER", "BROWSER", "SSH_ASKPASS", "BASH_ENV", "ENV", "LESSOPEN", "NODE_PATH", "PERL5LIB", "RUBYLIB", "CD", "ERRORLEVEL", "DATE",
    "TIME", "RANDOM",
];

/// `NAME=value` as `export` of the other rules has it. The value may be read again as a part of a
/// line, so it holds nothing that acts there and leads nowhere else.
pub(super) fn sets(name: &str, value: &str) -> Option<Vec<Word>> {
    let upper = name.to_ascii_uppercase();
    let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !STEERS.contains(&upper.as_str());
    let steers = ["EVA", "GIT_", "LD_", "DYLD_"].iter().any(|start| upper.starts_with(start)) || upper.contains("WRAPPER") || upper.contains("RUNNER");
    let leads = value.contains("..") || value.contains(['\\', '~']) || value.starts_with('/') || value.chars().nth(1) == Some(':');
    let acts = value.contains(|c: char| "&|<>^\"%!();`$'".contains(c) || c.is_control());
    (plain && !steers && !leads && !acts).then(|| vec![word("export"), Word { quoted: true, ..word(&format!("{upper}={value}")) }])
}

/// A command in the words of the other rules, when its options say nothing that these leave out.
fn words_of(name: &Word, inner: bool, mut rest: Vec<Word>) -> Option<Vec<Word>> {
    let lower = name.text.to_ascii_lowercase();
    let own = lower.strip_suffix(".exe").filter(|_| !inner).unwrap_or(&lower);
    if matches!(own, "type" | "copy") {
        // `type nul > a.txt` makes an empty file.
        rest.iter_mut().filter(|w| w.text.eq_ignore_ascii_case("nul")).for_each(|w| w.text = "/dev/null".into());
    }
    let is_switch = |w: &&Word| w.text.starts_with('/') && !w.quoted && !w.is("/dev/null");
    // `/s/q` are two.
    let switches: Vec<String> = rest.iter().filter(is_switch).flat_map(|w| w.text[1..].split('/').map(str::to_ascii_lowercase).collect::<Vec<_>>()).collect();
    let only = |known: &[&str]| rest.iter().all(|w| !is_switch(&w) || !w.dynamic) && switches.iter().all(|given| known.contains(&given.split(':').next().unwrap_or(given)));
    let plain = |w: &Word| !w.text.contains('+');
    let named = rest.iter().filter(|w| !is_switch(w)).count();
    // Some programs take `-x` for `/x`, and `rd "/s"` may be an option or a folder.
    let odd = |w: &Word| !inner && w.text.starts_with('-') && !(own == "find" && w.quoted) || inner && w.quoted && w.text.starts_with('/');
    let translated = matches!(own, "more" | "xcopy" | "find" | "fc" | "tree" | "sort" | "timeout");
    if (translated || inner && !matches!(own, "echo" | "set" | "call" | "title")) && rest.iter().any(odd) {
        return None;
    }
    let fits = match own {
        // `"rd" src` starts a program of that name.
        _ if !inner && name.quoted && (OF_CMD.contains(&own) || name.text.contains(|c: char| "&|<>^%!=;,()'`".contains(c))) => false,
        "echo" => return Some(std::iter::once(word("echo")).chain(rest).collect()),
        "set" => {
            return match &rest[..] {
                [whole] if whole.quoted && !whole.dynamic => whole.text.split_once('=').and_then(|(name, value)| sets(name, value)),
                [name] if name.quoted || name.dynamic => None,
                [name, value] if !name.dynamic && !value.dynamic && !value.quoted => sets(&name.text, &value.text),
                _ => None,
            };
        }
        "call" => {
            // It reads its words a second time.
            let again = rest.iter().any(|w| w.dynamic || w.text.contains(|c: char| "%^&|<>\"".contains(c)));
            let program = rest.first().filter(|w| !again && !w.text.starts_with(':') && !OF_CMD.contains(&w.text.to_ascii_lowercase().as_str()))?;
            return words_of(program, false, rest[1..].to_vec());
        }
        "dir" => switches.iter().all(|given| given.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | ':'))),
        "type" => named > 0 && only(&[]),
        "more" => only(&["e", "c", "p", "s"]) && rest.iter().all(plain),
        "cd" | "chdir" | "pushd" => only(&["d"]),
        "popd" => rest.is_empty(),
        "md" | "mkdir" => named > 0 && only(&[]),
        "rd" | "rmdir" => named > 0 && only(&["s", "q"]),
        "del" | "erase" => named > 0 && only(&["s", "q", "f", "p", "a", "ah", "ar", "as", "a-h", "a-r", "a-s"]),
        "copy" => named > 0 && named < 3 && only(&["y", "-y", "v", "a", "b", "z", "n", "l", "d"]) && rest.iter().all(plain),
        "move" => named == 2 && only(&["y", "-y"]),
        "ren" | "rename" => named == 2 && only(&[]) && !rest[rest.len() - 1].text.contains(['/', '\\', ':']),
        "xcopy" => {
            (1..3).contains(&named) && only(&["e", "i", "q", "y", "-y", "s", "h", "k", "r", "c", "f", "l", "t", "d", "v", "g", "z", "j"])
        }
        "find" => named > 0 && only(&["v", "c", "n", "i", "off", "offline"]),
        "fc" => named == 2 && only(&["a", "b", "c", "l", "n", "t", "u", "w", "off", "offline"]),
        "tree" => only(&["f", "a"]),
        "sort" => only(&["r"]),
        "timeout" if only(&["t", "nobreak"]) && rest.iter().all(|w| is_switch(&w) || w.text.chars().all(|c| c.is_ascii_digit())) => return Some(vec![word("sleep")]),
        "date" | "time" => named == 0 && switches == ["t"],
        "exit" => only(&["b"]),
        "ver" | "vol" | "cls" | "title" => switches.is_empty(),
        _ if inner || own == "comp" => return None,
        // Every other program reads its words itself.
        _ => return Some(std::iter::once(name.clone()).chain(rest).collect()),
    };
    let named_first = |w: &Word| Word { text: own.to_string(), ..w.clone() };
    let renames = matches!(own, "ren" | "rename");
    let mut words = fits.then(|| in_cmd(own, &named_first(name), rest).0)?;
    if renames {
        beside(&mut words)?;
    }
    if matches!(own, "copy" | "xcopy") && named == 1 {
        words.push(word("."));
    }
    Some(words)
}

/// The new name of `ren folder\a b` is one in the same folder.
fn beside(words: &mut [Word]) -> Option<()> {
    let [.., from, to] = words else { return None };
    if let Some((folder, _)) = from.text.rsplit_once('/') {
        to.text = format!("{folder}/{}", to.text);
    }
    Some(())
}

/// What a loop runs once more, because a second round finds what the first one left behind. `None`
/// when it goes to another folder in each round.
pub(super) fn again(steps: &mut Vec<Step>, from: usize) -> Option<()> {
    let moves = |step: &Step| step.cmd.words.first().is_some_and(|w| w.is("cd") || w.is("popd"));
    if steps[from..].iter().any(moves) {
        return None;
    }
    steps.extend_from_within(from..);
    Some(())
}

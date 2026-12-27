//! One step of the work, and how it is written down once it is over.

use crate::line::Line;
use crate::signs::{DONE, FAILED, OPEN, STOPPED};
use crate::status::lasted;
use crate::theme::Role;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    Read,
    Search,
    Change,
    Run,
    Web,
    App,
    Helper,
    /// Seen in another way, such as a change of the plan. It has no row.
    Own,
    Other,
}

impl StepKind {
    /// The word an event carries. A word from a newer Eva is a step of no special kind.
    pub fn named(word: &str) -> Self {
        match word {
            "read" => Self::Read,
            "search" => Self::Search,
            "change" => Self::Change,
            "run" => Self::Run,
            "web" => Self::Web,
            "app" => Self::App,
            "helper" => Self::Helper,
            "own" => Self::Own,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StepState {
    #[default]
    Running,
    Waiting,
    Done,
    Failed,
    Refused,
}

impl StepState {
    /// The word an event carries.
    pub fn named(word: &str) -> Self {
        match word {
            "running" => Self::Running,
            "waiting" => Self::Waiting,
            "failed" => Self::Failed,
            "refused" => Self::Refused,
            _ => Self::Done,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The same id again is a newer state of the same step.
    pub id: String,
    pub kind: StepKind,
    pub state: StepState,
    /// What it does, in plain words.
    pub label: String,
    pub note: String,
    pub time: Option<Duration>,
    pub path: Option<String>,
    pub added: u32,
    pub removed: u32,
}

impl Step {
    /// A step of which only the words are known.
    pub fn said(id: &str, state: StepState, label: &str) -> Self {
        Self { id: id.into(), kind: StepKind::Other, state, label: as_typed(label), note: String::new(), time: None, path: None, added: 0, removed: 0 }
    }

    pub fn open(&self) -> bool {
        matches!(self.state, StepState::Running | StepState::Waiting)
    }

    /// A step that only looks at something. Several of them become one row.
    fn looks(&self) -> bool {
        self.state == StepState::Done && matches!(self.kind, StepKind::Read | StepKind::Search | StepKind::Web) || self.loads_a_plugin()
    }

    fn loads_a_plugin(&self) -> bool {
        self.state == StepState::Done && self.kind == StepKind::App && self.label.ends_with(": Load tools")
    }

    /// The first word of the label, and the rest of it. Loading one plugin is one thing to do.
    fn verb(&self) -> (&str, &str) {
        if self.loads_a_plugin() {
            return (&self.label, "");
        }
        self.label.split_once(' ').unwrap_or((&self.label, ""))
    }

    fn sign(&self) -> Line {
        let (role, sign) = match self.state {
            StepState::Done => (Role::Ok, DONE),
            StepState::Failed => (Role::Bad, FAILED),
            StepState::Refused => (Role::Dim, STOPPED),
            StepState::Running | StepState::Waiting => (Role::Dim, OPEN),
        };
        Line::new().with(role, sign)
    }

    /// Everything behind the words of the step.
    fn facts(&self) -> Line {
        let mut line = Line::new();
        if self.added > 0 {
            line = line.with(Role::Add, &format!(" +{}", self.added));
        }
        if self.removed > 0 {
            line = line.with(Role::Del, &format!(" −{}", self.removed));
        }
        let time = self.time.filter(|t| t.as_secs() > 0).map(lasted);
        let note = short_note(&self.note);
        for fact in time.iter().map(String::as_str).chain([note.as_ref()]).filter(|f| !f.is_empty()) {
            line = line.with(Role::Dim, &format!(" · {fact}"));
        }
        line
    }

    /// The row that stays when the step is over. In a narrow window the words give way first, as
    /// long as they can still be understood.
    pub fn row(&self, columns: usize) -> Line {
        let (sign, facts) = (self.sign().text(" "), self.facts());
        let words = Line::new().with(Role::Dim, &self.label);
        let left = columns.saturating_sub(sign.width() + facts.width());
        let words = if left >= SHORTEST { words.clip(left) } else { words };
        sign.and(words).and(facts).clip(columns)
    }
}

/// Render exit-code notes concisely (`ended with 1` -> `exit 1`).
fn short_note(note: &str) -> std::borrow::Cow<'_, str> {
    if let Some(code) = note.strip_prefix("ended with ") {
        if !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return format!("exit {code}").into();
        }
    }
    note.into()
}

/// The words of a step without the shell that only carries them, and without an inline script or
/// heredoc body pouring over the row.
pub fn as_typed(label: &str) -> String {
    for verb in ["Running ", "Ran ", "Not done: "] {
        let Some(command) = label.strip_prefix(verb) else { continue };
        return format!("{verb}{}", shorten_command(command));
    }
    label.into()
}

fn shorten_command(command: &str) -> String {
    let trimmed = command.trim_start();
    let mut words = trimmed.splitn(3, ' ');
    if let (Some(program), Some(flag), Some(rest)) = (words.next(), words.next(), words.next()) {
        let base = program.rsplit('/').next().unwrap_or(program);
        if matches!(base, "sh" | "bash" | "zsh" | "dash") && matches!(flag, "-c" | "-lc") {
            let body = rest.trim_start();
            if !body.is_empty() {
                if body.contains('\n') {
                    return format!("{base} {flag} …");
                }
                return shorten_inline(body);
            }
        }
    }
    shorten_inline(trimmed)
}

fn shorten_inline(cmd: &str) -> String {
    if let Some(short) = shorten_inline_flag(cmd) {
        return short;
    }
    if let Some(short) = shorten_heredoc(cmd) {
        return short;
    }
    if let Some((first, rest)) = cmd.split_once('\n') {
        let first = first.trim_end();
        if !first.is_empty() && !rest.trim().is_empty() {
            return format!("{first} …");
        }
    }
    cmd.to_string()
}

/// Shorten `python3 -c …`, `node -e …`, `ruby -e …`, `perl -e …` (and multi-line `bash -c …`).
fn shorten_inline_flag(cmd: &str) -> Option<String> {
    let (prog, mut at) = next_token(cmd, 0)?;
    let base = prog.rsplit('/').next().unwrap_or(prog);
    let flags: &[&str] = if base == "python" || base == "python3" || base.starts_with("python3.") {
        &["-c"]
    } else if base == "node" {
        &["-e", "--eval"]
    } else if base == "ruby" {
        &["-e"]
    } else if base == "perl" {
        &["-e", "-E"]
    } else {
        return None;
    };
    while let Some((tok, end)) = next_token(cmd, at) {
        if flags.contains(&tok) {
            let rest = cmd[end..].trim_start();
            return (!rest.is_empty()).then(|| format!("{} …", cmd[..end].trim_end()));
        }
        // Handle joined flag + quote such as `python3 -c'print(1)'`.
        if let Some(flag) = flags.iter().find(|f| tok.starts_with(**f) && tok[f.len()..].starts_with(['\'', '"'])) {
            let flag_start = end - tok.len();
            return Some(format!("{}{} …", &cmd[..flag_start], flag));
        }
        // Only skip simple option flags that do not take an argument (never `-m pytest -c ...`).
        if tok.starts_with('-') && tok.len() == 2 && !matches!(tok, "-m" | "-I" | "-r" | "-W" | "-X" | "-C") {
            at = end;
            continue;
        }
        break;
    }
    None
}

/// Shorten heredocs such as `python3 - <<'EOF' ...` -> `python3 - …` and
/// `cat > notes.txt <<'EOF' ...` -> `cat > notes.txt …`.
fn shorten_heredoc(cmd: &str) -> Option<String> {
    let at = find_unquoted_heredoc(cmd)?;
    let before = cmd[..at].trim_end();
    if before.is_empty() {
        return None;
    }
    let after_op = cmd[at + 2..].strip_prefix('-').unwrap_or(&cmd[at + 2..]);
    let delim_start = cmd.len() - after_op.len();
    let (_, after_delim) = next_token(cmd, delim_start)?;
    // Keep a file redirection written immediately after the heredoc delimiter (e.g. `cat <<'EOF' > notes.txt`).
    let mut head = before.to_string();
    if let Some((tok, end)) = next_token(cmd, after_delim) {
        if tok.starts_with('>') {
            head.push(' ');
            head.push_str(tok);
            if matches!(tok, ">" | ">>" | ">|" | "&>" | "1>" | "2>") {
                if let Some((target, _)) = next_token(cmd, end) {
                    head.push(' ');
                    head.push_str(target);
                }
            }
        }
    }
    Some(format!("{head} …"))
}

fn find_unquoted_heredoc(cmd: &str) -> Option<usize> {
    let bytes = cmd.as_bytes();
    let mut i = 0;
    let mut quote = 0u8;
    while i + 1 < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if quote == b'"' && b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        if b == b'\'' || b == b'"' {
            quote = b;
            i += 1;
            continue;
        }
        if b == b'<' && bytes[i + 1] == b'<' {
            // Skip here-strings (`<<<`).
            if bytes.get(i + 2) == Some(&b'<') {
                i += 3;
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn next_token(s: &str, from: usize) -> Option<(&str, usize)> {
    let rest = s.get(from..)?;
    let skip = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    let start = from + skip;
    let tail = &s[start..];
    if tail.is_empty() || tail.starts_with('\n') {
        return None;
    }
    let len = tail.find(|c: char| c.is_whitespace()).unwrap_or(tail.len());
    Some((&s[start..start + len], start + len))
}

/// Words shorter than this say nothing any more.
const SHORTEST: usize = 16;
/// Rows that one group of steps may take.
const GROUP: usize = 3;

/// The steps of a turn: which ones run, and what to write down of the others.
#[derive(Clone, Debug, Default)]
pub struct Steps {
    running: Vec<Step>,
    /// Steps that only looked at something and began with the same word. They are written down
    /// together, once something else comes.
    looked: Vec<Step>,
}

impl Steps {
    /// Take a new state of a step. Returns the rows that can be printed for good.
    pub fn take(&mut self, step: Step, columns: usize) -> Vec<Line> {
        let at = self.running.iter().position(|s| s.id == step.id);
        if step.open() {
            match at {
                Some(at) => self.running[at] = step,
                None => self.running.push(step),
            }
            return Vec::new();
        }
        if let Some(at) = at {
            self.running.remove(at);
        }
        if step.looks() {
            let other = self.looked.first().is_some_and(|first| first.kind != step.kind || first.verb().0 != step.verb().0);
            let rows = if other { self.flush(columns) } else { Vec::new() };
            self.looked.push(step);
            return rows;
        }
        let mut rows = self.flush(columns);
        rows.push(step.row(columns));
        rows
    }

    /// Something else comes: write down what was held back.
    pub fn flush(&mut self, columns: usize) -> Vec<Line> {
        let rows = self.held(columns);
        self.looked.clear();
        rows
    }

    /// Whether some are over and not written down yet.
    pub fn holds(&self) -> bool {
        !self.looked.is_empty()
    }

    /// The steps that are over and not written down yet.
    pub fn held(&self, columns: usize) -> Vec<Line> {
        let Some(first) = self.looked.first() else { return Vec::new() };
        let (verb, _) = first.verb();
        let mut names: Vec<(&str, usize)> = Vec::new();
        for (_, name) in self.looked.iter().map(Step::verb) {
            match names.iter_mut().find(|(known, _)| *known == name) {
                Some((_, times)) => *times += 1,
                None => names.push((name, 1)),
            }
        }
        let names: Vec<String> = names.into_iter().map(|(name, times)| match times {
            1 => name.to_string(),
            2 => format!("{name} twice"),
            _ => format!("{name} {times} times"),
        }).collect();
        let time = self.looked.iter().filter_map(|step| step.time).sum();
        let row = |shown: usize| {
            let more = names.len() - shown;
            let all = match (&names[..shown], more) {
                ([one], 0) => one.clone(),
                ([most @ .., last], 0) => format!("{} and {last}", most.join(", ")),
                (most, more) => format!("{} and {more} more", most.join(", ")),
            };
            let whole = Step { label: format!("{verb} {}", all.trim_start()).trim_end().into(), note: String::new(), time: Some(time), ..first.clone() };
            whole.sign().with(Role::Dim, &format!(" {}", whole.label)).and(whole.facts()).wrap(columns, 2)
        };
        let shown = (1..=names.len()).rev().find(|shown| row(*shown).len() <= GROUP).unwrap_or(1);
        let mut rows = row(shown);
        rows.truncate(GROUP);
        rows
    }

    pub fn running(&self) -> Vec<&Step> {
        self.running.iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_stands_without_its_shell() {
        for (label, shown) in [
            ("Ran sh -c ls | wc -l", "Ran ls | wc -l"),
            ("Running /bin/bash -lc cargo test", "Running cargo test"),
            ("Not done: sh -c git push", "Not done: git push"),
            ("Ran bash build.sh -c x", "Ran bash build.sh -c x"),
            ("Ran sh -c", "Ran sh -c"),
            ("Read sh -c x", "Read sh -c x"),
        ] {
            assert_eq!(Step::said("a", StepState::Done, label).label, shown);
        }
    }

    #[test]
    fn a_step_is_written_once_when_it_is_over() {
        let mut steps = Steps::default();
        let step = |id: &str, state, label: &str| Step::said(id, state, label);
        assert!(steps.take(step("a", StepState::Running, "Running cargo test"), 80).is_empty());
        assert!(steps.take(step("b", StepState::Running, "Reading src/sum.rs"), 80).is_empty());
        assert_eq!(steps.running().len(), 2);
        let ended = Step { note: "ended with 101".into(), time: Some(Duration::from_secs(12)), ..step("a", StepState::Failed, "Ran cargo test") };
        let ended_row = steps.take(ended, 80).remove(0);
        assert_eq!(ended_row.plain(), "× Ran cargo test · 12 s · exit 101");
        assert_eq!(ended_row.spans()[0].role, Role::Bad);
        assert!(ended_row.spans()[1..].iter().all(|s| s.role == Role::Dim || s.text == " "), "{:?}", ended_row.spans());
        let changed = Step { added: 3, removed: 1, time: Some(Duration::from_millis(20)), ..step("c", StepState::Done, "Changed src/sum.rs") };
        assert_eq!(steps.take(changed, 80)[0].plain(), "✓ Changed src/sum.rs +3 −1");
        assert_eq!(steps.running().iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(StepKind::named("run"), StepKind::Run);
        assert_eq!(StepKind::named("something new"), StepKind::Other);
    }

    fn looked(verb: &str, name: &str, ms: u64) -> Step {
        let kind = if verb == "Read" { StepKind::Read } else { StepKind::Search };
        Step { kind, time: Some(Duration::from_millis(ms)), ..Step::said(name, StepState::Done, &format!("{verb} {name}")) }
    }

    fn words(rows: &[Line]) -> Vec<String> {
        rows.iter().map(Line::plain).collect()
    }

    #[test]
    fn steps_that_only_look_become_one_row_when_something_else_comes() {
        let mut steps = Steps::default();
        for name in ["src/cart.rs", "src/sum.rs", "tests/cart.rs"] {
            assert!(steps.take(looked("Read", name, 400), 80).is_empty());
        }
        assert_eq!(words(&steps.held(80)), ["✓ Read src/cart.rs, src/sum.rs and tests/cart.rs · 1 s"]);
        let rows = steps.take(looked("Searched", "for total in 3 files", 10), 80);
        assert_eq!(words(&rows), ["✓ Read src/cart.rs, src/sum.rs and tests/cart.rs · 1 s"]);
        let rows = steps.take(Step::said("x", StepState::Done, "Ran cargo test"), 80);
        assert_eq!(words(&rows), ["✓ Searched for total in 3 files", "✓ Ran cargo test"]);
        assert!(steps.flush(80).is_empty());
        // The same file twice is told, and a step that failed always has a row of its own.
        steps.take(looked("Read", "a.rs", 1), 80);
        steps.take(looked("Read", "a.rs", 1), 80);
        let failed = Step { kind: StepKind::Read, ..Step::said("y", StepState::Failed, "Could not read b.rs") };
        assert_eq!(words(&steps.take(failed, 80)), ["✓ Read a.rs twice", "× Could not read b.rs"]);
    }

    #[test]
    fn a_long_group_takes_three_rows_at_most() {
        let mut steps = Steps::default();
        for n in 0..40 {
            steps.take(looked("Read", &format!("src/part_{n}/file.rs"), 100), 60);
        }
        for columns in [20, 40, 60, 80, 120, 200] {
            let rows = steps.held(columns);
            assert!(rows.len() <= 3 && rows.iter().all(|row| row.width() <= columns), "{columns}: {:?}", words(&rows));
        }
        assert!(words(&steps.held(60)).concat().contains(" more · 4 s"), "{:?}", words(&steps.held(60)));
    }

    #[test]
    fn inline_scripts_and_heredocs_are_shortened_in_step_rows() {
        for (label, shown) in [
            ("Ran python3 -c import sys; print(sys.version)", "Ran python3 -c …"),
            ("Ran python3 -c 'import sys\nprint(1)'", "Ran python3 -c …"),
            ("Ran python3 - <<'EOF' x1 = 1 EOF", "Ran python3 - …"),
            ("Ran cat > notes.txt <<'EOF' hello world EOF", "Ran cat > notes.txt …"),
            ("Not done: cat > /home/user/notes.txt <<'EOF' hello EOF", "Not done: cat > /home/user/notes.txt …"),
            ("Ran cat <<'EOF' > notes.txt hello EOF", "Ran cat > notes.txt …"),
            ("Ran node -e console.log(1)", "Ran node -e …"),
            ("Ran ruby -e puts 1", "Ran ruby -e …"),
            ("Ran perl -e print 1", "Ran perl -e …"),
            ("Ran bash -c 'echo one\necho two'", "Ran bash -c …"),
            ("Ran sh -c python3 -c import sys; print(1)", "Ran python3 -c …"),
            ("Ran python3 script.py -c foo", "Ran python3 script.py -c foo"),
            ("Ran python3 -m pytest -c pytest.ini", "Ran python3 -m pytest -c pytest.ini"),
            ("Ran bc <<< '2+2'", "Ran bc <<< '2+2'"),
            ("Ran echo 'a << b'", "Ran echo 'a << b'"),
        ] {
            assert_eq!(Step::said("a", StepState::Done, label).label, shown, "{label}");
        }
    }

    #[test]
    fn a_narrow_window_keeps_what_came_of_a_step() {
        let long = Step { note: "ended with 101".into(), ..Step::said("a", StepState::Failed, "Ran cargo test --workspace --all-features") };
        assert_eq!(long.row(48).plain(), "× Ran cargo test --workspace --all-f… · exit 101");
        let refused = Step { note: "you said no".into(), ..Step::said("a", StepState::Refused, "Not done: git push") };
        assert_eq!(refused.row(80).plain(), "– Not done: git push · you said no");
        assert_eq!(refused.row(80).spans()[0].role, Role::Dim);
        assert!((1..50).all(|columns| long.row(columns).width() <= columns));
    }

    #[test]
    fn loading_the_tools_of_one_plugin_again_and_again_is_one_row() {
        let step = |id: &str, state, label: &str| Step { kind: StepKind::App, ..Step::said(id, state, label) };
        let mut steps = Steps::default();
        for id in ["1", "2", "3"] {
            assert!(steps.take(step(id, StepState::Done, "Playwright: Load tools"), 80).is_empty());
        }
        let rows = steps.take(step("4", StepState::Done, "Google Drive: Load tools"), 80);
        assert_eq!(words(&rows), ["✓ Playwright: Load tools 3 times"]);
        let rows = steps.take(step("5", StepState::Failed, "Google Drive: Load tools"), 80);
        assert_eq!(words(&rows), ["✓ Google Drive: Load tools", "× Google Drive: Load tools"], "what failed stays to be seen");
        let rows = steps.take(step("6", StepState::Done, "Google Drive: Search"), 80);
        assert_eq!(words(&rows), ["✓ Google Drive: Search"]);
    }
}

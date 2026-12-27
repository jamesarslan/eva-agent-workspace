//! What a command does on another computer. The words after `ssh host` run there, so they go by the
//! same rules as here, only that no folder there is known.
use super::{
    analyze_one, analyze_source, is_shell, operands, parse_shell, push_once, reason, resolve, own, windows, Cmd, Ctx, Finding, Word,
};

/// Options of ssh whose value is the next word when it does not follow at once.
const SSH_VALUES: &str = "BbcDEeFIiJLlmOoPpQRSWw";
/// The same for scp and sftp.
const COPY_VALUES: &str = "BcDFiJloPRSsX";

struct Judge<'a> {
    ctx: &'a Ctx,
    depth: usize,
    f: &'a mut Vec<Finding>,
}

impl Judge<'_> {
    /// Shell source that runs on this computer, such as a `ProxyCommand`.
    fn here(&mut self, src: &Word) {
        self.source(src, &mut self.ctx.clone());
    }

    /// Shell source that runs on the other computer, in the home folder there.
    fn there(&mut self, src: &Word) {
        self.source(src, &mut Ctx::elsewhere());
        // The other computer can be one with Windows, where another shell reads the same text.
        windows::refuses(&src.text, &Ctx::elsewhere(), self.depth, self.f);
    }

    fn source(&mut self, src: &Word, ctx: &mut Ctx) {
        // The shell that reads this text sees the value, with any command in it.
        if src.dynamic {
            push_once(self.f, Finding::ask(reason::UNREADABLE));
        }
        analyze_source(&src.text, ctx, self.depth, self.f, &mut false, true);
    }

    /// One option of ssh, scp or sftp that starts a program.
    fn option(&mut self, letter: char, value: &Word) {
        match letter {
            'F' if !matches!(value.text.as_str(), "none" | "/dev/null") => push_once(self.f, Finding::ask(reason::RUNS_CODE)),
            'o' => {
                let text = value.text.trim_start();
                let Some((name, command)) = text.split_once(|c: char| c == '=' || c.is_whitespace()) else { return };
                let command = command.trim_start_matches(|c: char| c == '=' || c.is_whitespace());
                let command = Word { text: command.into(), ..value.clone() };
                match name.to_ascii_lowercase().as_str() {
                    _ if command.is("none") => {}
                    "proxycommand" | "localcommand" | "knownhostscommand" => self.here(&command),
                    "remotecommand" => self.there(&command),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Read the options at `at` and return where the next other word stands.
    fn options(&mut self, args: &[&Word], mut at: usize, values: &str, copies: bool) -> usize {
        while let Some(w) = args.get(at).filter(|w| w.is_flag() && !w.is("--")) {
            at += 1;
            for (i, letter) in w.text.char_indices().skip(1) {
                if !values.contains(letter) {
                    continue;
                }
                let rest = &w.text[i + letter.len_utf8()..];
                let value = if rest.is_empty() {
                    at += 1;
                    args.get(at - 1).map(|next| (*next).clone())
                } else {
                    Some(Word { text: rest.into(), ..(*w).clone() })
                };
                if let Some(value) = value {
                    if copies && letter == 'S' {
                        self.here(&value);
                    }
                    self.option(letter, &value);
                }
                break;
            }
        }
        at
    }
}

/// Judge a program that reaches another computer: what it runs there, and what its options run here.
/// `fed` is the text on its standard input.
pub(super) fn judge(p: &str, args: &[&Word], fed: &[String], ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    push_once(f, Finding::ask(reason::REMOTE));
    let mut judge = Judge { ctx, depth, f };
    match p {
        "ssh" | "autossh" => {
            // autossh has one option of its own with a value.
            let values = if p == "ssh" { SSH_VALUES.to_string() } else { format!("{SSH_VALUES}M") };
            let mut at = judge.options(args, 0, &values, false);
            at += usize::from(args.get(at).is_some_and(|w| w.is("--")));
            // ssh reads options after the name of the computer as well.
            at = judge.options(args, at + 1, &values, false);
            at += usize::from(args.get(at).is_some_and(|w| w.is("--")));
            let there = joined(args.get(at..).unwrap_or(&[]));
            judge.there(&there);
            if there.text.trim().is_empty() || starts_shell(&there.text, depth) {
                for text in fed {
                    judge.there(&Word { text: text.clone(), ..Word::default() });
                }
            }
        }
        "mosh" => {
            for w in args.iter().take_while(|w| w.is_flag() && !w.is("--")) {
                match w.text.split_once('=') {
                    Some(("--ssh", value)) => judge.here(&Word { text: value.into(), ..(*w).clone() }),
                    Some(("--server", value)) => judge.there(&Word { text: value.into(), ..(*w).clone() }),
                    _ => {}
                }
            }
            // mosh hands the words on as they are, without a shell.
            let words = operands(args).into_iter().skip(1).cloned().collect::<Vec<_>>();
            if !words.is_empty() {
                let there = Cmd { words, ..Cmd::default() };
                analyze_one(&there, &[], &mut Ctx::elsewhere(), depth + 1, judge.f, &mut false);
            }
        }
        "scp" | "sftp" => {
            let mut at = 0;
            while at < args.len() {
                at = judge.options(args, at, COPY_VALUES, true) + 1;
            }
        }
        _ => {}
    }
}

/// rsync starts programs on both sides, and can empty the folder it copies to.
pub(super) fn judge_rsync(args: &[&Word], ctx: &Ctx, depth: usize, f: &mut Vec<Finding>) {
    let mut judge = Judge { ctx, depth, f };
    let mut empties = false;
    for (i, w) in args.iter().enumerate() {
        let next = || args.get(i + 1).map(|next| (*next).clone());
        let named = |name: &str| w.text.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')).map(|value| Word { text: value.into(), ..(*w).clone() });
        let short = w.text.starts_with('-') && !w.text.starts_with("--") && w.text.ends_with('e');
        if let Some(src) = named("--rsh").or_else(|| (short || w.is("--rsh")).then(next).flatten()) {
            judge.here(&src);
        }
        if let Some(src) = named("--rsync-path").or_else(|| w.is("--rsync-path").then(next).flatten()) {
            judge.there(&src);
        }
        empties |= w.text.starts_with("--del");
    }
    let Some(target) = operands(args).last().map(|w| w.text.as_str()).filter(|_| empties) else { return };
    let ground = match target.split_once(':') {
        Some((host, folder)) if !host.contains('/') && !(cfg!(windows) && own::has_drive(target)) => {
            Ctx::elsewhere().is_ground(Some(folder.trim_start_matches(':')).filter(|folder| !folder.is_empty()).unwrap_or("~"))
        }
        _ => ctx.is_ground(target),
    };
    if ground {
        push_once(judge.f, Finding::irreversible(reason::WIPE));
    }
}

/// ssh joins its words with spaces, and the shell on the other computer reads them again.
fn joined(words: &[&Word]) -> Word {
    Word {
        text: words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
        dynamic: words.iter().any(|w| w.dynamic),
        ..Word::default()
    }
}

/// Whether the command there is a shell, which then runs the text that is fed to it.
fn starts_shell(src: &str, depth: usize) -> bool {
    parse_shell(src, depth + 1, &mut 0)
        .is_ok_and(|cmds| cmds.iter().any(|c| resolve(&c.words).inv.is_some_and(|inv| is_shell(&inv.program))))
}

impl Ctx {
    /// Another computer: nothing there is in the project, and work starts in the home folder.
    fn elsewhere() -> Self {
        Self { project: None, cwd: Some(own::home_dir()), left_project: false, bash: true, tests: false, elsewhere: true, loops: Vec::new(), made: Vec::new(), seen: Default::default(), written: Vec::new(), scripts: Vec::new(), loaded: Vec::new() }
    }
}

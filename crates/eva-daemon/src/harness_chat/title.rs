//! The title of a question about a command: what it does in plain words, when that is clear. The
//! command itself always stands in full below it.
const UNCLEAR: &str = "Run a command?";

/// The title for `command`, which runs in the folder `inside` of the project and for up to `time`.
pub(crate) fn of_command(command: &str, inside: &str, time: Option<&str>) -> String {
    let deed = deed(command, 0).unwrap_or_else(|| UNCLEAR.trim_end_matches('?').into());
    let inside = eva_approvals::visible_name(inside.trim());
    let inside = inside.trim_start_matches("./").trim_end_matches('/');
    let place = if matches!(inside, "" | ".") { String::new() } else { format!(" in {inside}") };
    format!("{deed}{place}{}?", time.map_or(String::new(), |time| format!(" {time}")))
}

fn deed(command: &str, depth: u8) -> Option<String> {
    let words = one_command(command)?;
    let words: Vec<&str> = words.iter().map(String::as_str).skip_while(|word| is_variable(word)).collect();
    let (program, rest) = words.split_first()?;
    let program = program.rsplit(['/', '\\']).next().unwrap_or(program).to_ascii_lowercase();
    match program.trim_end_matches(".exe") {
        "sh" | "bash" | "zsh" | "dash" | "ksh" if depth < 2 => match rest {
            ["-c" | "-lc" | "-ec" | "-euc", line] => deed(line, depth + 1),
            _ => None,
        },
        "rm" => delete(rest),
        "rmdir" => match rest {
            [folder] => Some(format!("Delete the folder {}", name(folder)?)),
            _ => None,
        },
        "git" => git(rest),
        // What runs there is the deed, not the way to it.
        "ssh" => match rest {
            [host] => Some(format!("Connect to {}", plain(host)?)),
            [host, _, ..] if !host.starts_with('-') => Some(format!("Run a command on {}", plain(host)?)),
            _ => None,
        },
        "npm" | "pnpm" | "yarn" | "bun" | "pip" | "pip3" | "cargo" | "brew" | "apt" | "apt-get" => install(rest),
        "kill" | "pkill" | "killall" => Some("Stop a running program".into()),
        _ => None,
    }
}

fn delete(rest: &[&str]) -> Option<String> {
    let options = rest.iter().take_while(|word| word.starts_with('-') && **word != "--").count();
    let whole_folders = rest[..options].iter().any(|word| *word == "--recursive" || !word.starts_with("--") && word.contains(['r', 'R']));
    let files: Vec<&str> = rest[options..].iter().copied().filter(|word| *word != "--").collect();
    match files[..] {
        [] => None,
        _ if files.iter().any(|file| file.starts_with('-')) => None,
        [one] if whole_folders && !one.contains(['*', '?', '[', '{']) => Some(format!("Delete the folder {}", name(one)?)),
        [one] => Some(format!("Delete {}", name(one)?)),
        _ => Some(format!("Delete {} {}", files.len(), if whole_folders { "things" } else { "files" })),
    }
}

fn git(rest: &[&str]) -> Option<String> {
    let (what, rest) = rest.split_first()?;
    let is_short = |word: &str, letter: char| word.starts_with('-') && !word.starts_with("--") && word.contains(letter);
    match (*what, rest) {
        ("push", rest) => {
            // These delete or overwrite there what the title would not say.
            if rest.iter().any(|word| word.starts_with([':', '+']) || matches!(*word, "--delete" | "--mirror" | "--prune") || is_short(word, 'd')) {
                return None;
            }
            let force = rest.iter().any(|word| word.starts_with("--force") || is_short(word, 'f'));
            let to = rest.iter().find(|word| !word.starts_with('-')).and_then(|to| plain(to));
            let says = if force { "Overwrite the branch" } else { "Push" };
            Some(match to {
                Some(to) if force => format!("{says} at {to}"),
                Some(to) => format!("{says} to {to}"),
                None if force => format!("{says} at the server"),
                None => format!("{says} the commits"),
            })
        }
        ("reset", ["--hard"] | ["--hard", "HEAD"]) => Some("Throw away the changes without a commit".into()),
        ("clean", rest) if !rest.iter().any(|word| is_short(word, 'n') || *word == "--dry-run") => Some("Delete files that Git does not hold".into()),
        ("branch", ["-d" | "-D" | "--delete", branch]) => Some(format!("Delete the branch {}", name(branch)?)),
        _ => None,
    }
}

fn install(rest: &[&str]) -> Option<String> {
    let (_, packages) = rest.split_first().filter(|(what, _)| matches!(**what, "install" | "add" | "i"))?;
    let named: Vec<&str> = packages.iter().copied().filter(|word| !matches!(*word, "-g" | "--global" | "-D" | "--save-dev" | "-U" | "--upgrade" | "-y" | "--locked")).collect();
    match named[..] {
        [one] if !one.starts_with(['-', '.', '/']) => Some(plain(one).map_or_else(|| "Install a package".into(), |one| format!("Install {one}"))),
        _ => Some("Install packages".into()),
    }
}

/// A file or a branch, as it can stand in a line.
fn name(raw: &str) -> Option<String> {
    let short = raw.strip_prefix("./").unwrap_or(raw);
    let short = if short.len() > 1 { short.trim_end_matches('/') } else { short };
    let shown = eva_approvals::visible_name(if short.is_empty() { raw } else { short });
    (!shown.trim().is_empty() && shown.chars().count() <= 80).then_some(shown)
}

/// A name without anything that could hold a password, as an address can.
fn plain(raw: &str) -> Option<String> {
    let fits = raw.chars().all(|c| c.is_ascii_alphanumeric() || "@/._-".contains(c)) && raw.chars().count() <= 80;
    (fits && !raw.is_empty() && !raw.starts_with('-')).then(|| raw.to_string())
}

fn is_variable(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// The words of a line that holds one command. `None` for more than one, and for what writes a file
/// or starts something inside it, so that no title hides a second deed.
fn one_command(line: &str) -> Option<Vec<String>> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None::<char>);
    let mut signs = line.trim().chars().peekable();
    while let Some(c) = signs.next() {
        match (quote, c) {
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('\''), _) => word.get_or_insert_default().push(c),
            (_, '`') => return None,
            (_, '$') if signs.peek() == Some(&'(') => return None,
            (_, '\\') => match signs.next()? {
                '\n' => {}
                next => word.get_or_insert_default().push(next),
            },
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, ';' | '|' | '&' | '\n' | '\r' | '<' | '>' | '(' | ')') => return None,
            (None, _) if c.is_whitespace() => words.extend(word.take()),
            (None, _) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

#[cfg(test)]
mod tests {
    use super::of_command;

    #[test]
    fn a_title_says_what_a_command_does_and_never_hides_more() {
        for (command, title) in [
            ("rm -rf data", "Delete the folder data?"),
            ("sh -c 'rm -r ./data/'", "Delete the folder data?"),
            ("rm -rf data/*", "Delete data/*?"),
            ("rm old.log", "Delete old.log?"),
            ("rm a.txt b.txt", "Delete 2 files?"),
            ("rm -rf /", "Delete the folder /?"),
            ("rm -- a --b", "Run a command?"),
            ("git push -u origin feature", "Push to origin?"),
            ("git push", "Push the commits?"),
            ("git push -uf origin main", "Overwrite the branch at origin?"),
            ("git push --force-with-lease origin main", "Overwrite the branch at origin?"),
            ("git push origin --delete main", "Run a command?"),
            ("git push origin :main", "Run a command?"),
            ("git push https://user:secret@example.com/a.git main", "Push the commits?"),
            ("git reset --hard", "Throw away the changes without a commit?"),
            ("git reset --hard HEAD~3", "Run a command?"),
            ("git -c alias.x=y push", "Run a command?"),
            ("ssh gpu-box", "Connect to gpu-box?"),
            ("ssh gpu-box rm -rf data", "Run a command on gpu-box?"),
            ("ssh -o ProxyCommand=x gpu-box", "Run a command?"),
            ("npm install left-pad", "Install left-pad?"),
            ("pip install -r needs.txt", "Install packages?"),
            ("pip install https://user:secret@example.com/a.zip", "Install a package?"),
            ("python3 check.py", "Run a command?"),
            ("rm -rf data && git push origin main", "Run a command?"),
            ("rm -rf \"$(cat list)\"", "Run a command?"),
            ("rm a.txt > b.txt", "Run a command?"),
            ("(rm a.txt)", "Run a command?"),
        ] {
            assert_eq!(of_command(command, "", None), title, "{command}");
        }
        assert_eq!(of_command("rm -rf data", "./web/", Some("for up to 10 minutes")), "Delete the folder data in web for up to 10 minutes?");
        assert_eq!(of_command("make", "web\nand more", None), "Run a command in web\\x0aand more?");
    }
}

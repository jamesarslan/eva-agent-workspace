//! What the words behind `eva` mean: a message to her, or one of her commands. A word that looks
//! like a mistyped command is never sent.

use super::Which;

/// A command by one of its names, and the words that can follow it.
pub(crate) struct Known {
    pub(crate) name: String,
    pub(crate) words: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Door {
    /// Open the conversation.
    Front(Asked),
    /// It is a command, or an option of one.
    Command,
    /// Nothing is sent and nothing is started. The sentence says why.
    No(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    pub(crate) which: Which,
    pub(crate) model: Option<String>,
    pub(crate) first: Option<String>,
    /// The other options, as `eva chat --local` and `eva run` write them.
    pub(crate) options: Vec<String>,
    /// Answer once and leave, whatever sits at the other end: `eva run`.
    pub(crate) print: bool,
}

/// Every option that `eva` alone accepts, shown by `eva help all`.
pub(crate) const HELP_OPTIONS: &[(&str, &str)] = &[
    ("-c, --continue", "Go on with the last chat of this folder"),
    ("-r, --resume [WORDS]", "Choose an earlier chat, or search by words (with -p: session ID)"),
    ("-m, --model <MODEL>", "Use this model"),
    ("--preset <NAME>", "Use a Native model preset (eva native list)"),
    ("--no-workers", "Work alone, even for swarm requests"),
    ("-p, --print", "Do one task without a screen (takes --json)"),
    ("--ask <WHEN>", "Choose when Eva asks (smart, edits, changes, everything)"),
    ("--yolo", "Full access for this start [aliases: --dangerously-skip-permissions, --bypass]"),
    ("--thinking, --effort <LEVEL>", "How hard the model thinks"),
    ("--add-dir <FOLDER>", "Open another folder too (may be repeated)"),
    ("--allow <files|all>", "Override --ask for file edits (Balanced) or edits and commands (Turbo)"),
    ("--system-prompt <TEXT>", "Your own instructions in place of Eva's"),
    ("--append-system-prompt <TEXT>", "Your own instructions behind Eva's"),
    ("--max-steps, --max-turns <N>", "Maximum number of model steps in one turn"),
    ("--no-web", "Turn off web tools"),
    ("--no-plugins", "Use no plugins"),
    ("--show-thinking", "Show model thinking text when available"),
    ("--file <PATH>", "Send a file along (with -p only; may be repeated)"),
    ("--output-format <FORMAT>", "Print text, json, or stream-json (with -p only)"),
    ("--check <COMMAND>", "Run a command to check when the work is done (with -p only)"),
    ("--", "Send the remaining words as a message"),
];

/// An option in front of a message, with the names that people know from other programs. The second
/// name is the one that `eva run` has.
const OPTIONS: [(&str, &str, Takes); 20] = [
    ("--preset", "--preset", Takes::Word),
    ("--no-workers", "--no-workers", Takes::Nothing),
    ("--yolo", "--yolo", Takes::Nothing),
    ("--dangerously-skip-permissions", "--yolo", Takes::Nothing),
    ("--bypass", "--yolo", Takes::Nothing),
    ("--effort", "--thinking", Takes::Word),
    ("--thinking", "--thinking", Takes::Word),
    ("--add-dir", "--add-dir", Takes::Word),
    ("--system-prompt", "--system-prompt", Takes::Word),
    ("--append-system-prompt", "--append-system-prompt", Takes::Word),
    ("--max-turns", "--max-steps", Takes::Word),
    ("--max-steps", "--max-steps", Takes::Word),
    ("--no-web", "--no-web", Takes::Nothing),
    ("--no-plugins", "--no-plugins", Takes::Nothing),
    ("--show-thinking", "--show-thinking", Takes::Nothing),
    ("--file", "--file", Takes::ForRun),
    ("--output-format", "--output-format", Takes::ForRun),
    ("--check", "--check", Takes::ForRun),
    ("--ask", "--ask", Takes::Word),
    ("--allow", "--allow", Takes::Word),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Takes {
    Nothing,
    Word,
    /// A word, and only an answer that is printed can use it.
    ForRun,
}

/// The option that is typed here, and the word that is joined to it with `=`.
fn option_of(arg: &str) -> Option<(&'static str, Takes, Option<&str>)> {
    let (name, joined) = arg.split_once('=').map_or((arg, None), |(name, word)| (name, Some(word)));
    let (_, own, takes) = OPTIONS.iter().find(|(known, ..)| *known == name)?;
    (joined.is_none() || *takes != Takes::Nothing).then_some((own, *takes, joined))
}

/// Whether an option belongs to a conversation and not to a command.
fn is_ours(arg: &str) -> bool {
    matches!(arg, "-c" | "-r" | "-m" | "-p" | "--continue" | "--resume" | "--model" | "--print" | "--") || arg.starts_with("--model=") || option_of(arg).is_some()
}

/// Every command with its other names, from the one list that clap has.
pub(crate) fn known(command: &clap::Command) -> Vec<Known> {
    let names = |command: &clap::Command| -> Vec<String> {
        std::iter::once(command.get_name()).chain(command.get_all_aliases()).map(str::to_string).collect()
    };
    let help = Known { name: "help".into(), words: Vec::new() };
    let all = command.get_subcommands().flat_map(|sub| {
        let words: Vec<String> = sub.get_subcommands().flat_map(names).collect();
        names(sub).into_iter().map(move |name| Known { name, words: words.clone() })
    });
    all.chain([help]).collect()
}

/// `names` is asked only when there is a word that can be a command.
pub(crate) fn door(args: &[String], names: impl FnOnce() -> Vec<Known>) -> Door {
    let Some(first) = args.first() else { return front(args) };
    if is_ours(first) {
        return front(args);
    }
    if first.starts_with('-') {
        return Door::Command;
    }
    let names = names();
    if names.iter().any(|known| known.name == *first) {
        return Door::Command;
    }
    // Every option behind it has to be one of a conversation: the message may be about an option.
    let ours = || args[1..].iter().filter(|arg| arg.starts_with('-') && arg.len() > 1).all(|arg| is_ours(arg));
    if first.chars().any(char::is_whitespace) && ours() {
        return front(args);
    }
    if first.trim().is_empty() {
        return Door::No("There is nothing to say in an empty message.".into());
    }
    let near = names.iter().filter(|known| near(first, &known.name)).min_by_key(|known| distance(first, &known.name));
    let option = args.iter().any(|arg| arg.starts_with('-') && arg.len() > 1);
    let mistyped = near.filter(|known| args.get(1).is_some_and(|word| known.words.contains(word)));
    if args.len() > 1 && !option && mistyped.is_none() {
        return front(args);
    }
    let meant = near.map(|known| {
        let rest = args[1..].iter().map(|arg| format!(" {arg}")).collect::<String>();
        format!("Did you mean eva {}{}? ", known.name, if mistyped.is_some() { rest } else { String::new() })
    });
    let say = if args.len() == 1 { format!("eva -- {first}") } else { format!("eva \"{}\"", args.join(" ")) };
    Door::No(format!("There is no command {first}. {}To say it to Eva: {say}", meant.unwrap_or_default()))
}

fn front(args: &[String]) -> Door {
    let mut asked = Asked { which: Which::New, model: None, first: None, options: Vec::new(), print: false };
    let mut words: Vec<&str> = Vec::new();
    let mut only_run = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--continue" => asked.which = Which::Last,
            "-r" | "--resume" => asked.which = Which::Choose(String::new()),
            "-m" | "--model" => match args.next() {
                Some(model) => asked.model = Some(model.clone()),
                None => return Door::No(format!("{arg} wants the name of a model: eva {arg} \"demo 8b\"")),
            },
            "-p" | "--print" => asked.print = true,
            "--json" if asked.print => asked.options.push("--json".into()),
            "--" => {
                words.extend(args.by_ref().map(String::as_str));
            }
            option if option.starts_with("--model=") => asked.model = Some(option["--model=".len()..].into()),
            option if option_of(option).is_some() => {
                let Some((own, takes, joined)) = option_of(option) else { continue };
                asked.options.push(own.into());
                if takes != Takes::Nothing {
                    match joined.map(str::to_string).or_else(|| args.next().cloned()) {
                        Some(word) => asked.options.push(word),
                        None => return Door::No(format!("{arg} wants a word after it.")),
                    }
                }
                only_run = only_run.or((takes == Takes::ForRun).then_some(own));
            }
            // Behind a message in quotes it is no part of the message, and to leave it out in silence
            // would do something else than was asked.
            option if option.starts_with('-') && option.len() > 1 && words.iter().all(|word| word.contains(char::is_whitespace)) => {
                return Door::No(format!("eva does not know {option} here. eva help all lists the options of eva."));
            }
            word => words.push(word),
        }
    }
    if let Some(option) = only_run.filter(|_| !asked.print) {
        return Door::No(format!("{option} is for an answer that is printed: eva -p {option} …"));
    }
    let words = Some(words.join(" ")).filter(|words| !words.trim().is_empty());
    match &mut asked.which {
        Which::Choose(find) => *find = words.unwrap_or_default(),
        _ => asked.first = words,
    }
    if asked.options.iter().any(|option| option == "--preset") && (asked.model.is_some() || asked.which != Which::New) {
        return Door::No("Use --preset for a new conversation without --model.".into());
    }
    Door::Front(asked)
}

/// The same as a command for a script: `eva run` with these words. `None` without a message, unless
/// `-p` says that the message comes from a pipe.
pub(crate) fn to_run(asked: &Asked) -> Option<Vec<String>> {
    if asked.first.is_none() && !asked.print {
        return None;
    }
    let mut args = vec!["eva".to_string(), "run".into()];
    if asked.which == Which::Last {
        args.push("--continue".into());
    }
    if let Some(model) = &asked.model {
        args.extend(["--model".into(), model.clone()]);
    }
    if let Which::Choose(id) = &asked.which {
        args.extend(["--session".into(), id.clone()]);
    }
    args.extend(asked.options.iter().cloned());
    args.extend(asked.first.iter().flat_map(|first| ["--".to_string(), first.clone()]));
    Some(args)
}

fn near(typed: &str, name: &str) -> bool {
    let most = if typed.chars().count() >= 6 { 2 } else { 1 };
    // A word of two letters is near to everything.
    typed.chars().count() > 2 && distance(typed, name) <= most
}

/// How many letters are missing, wrong or too many.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let changed = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = changed.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn open(typed: &[&str]) -> Door {
        let args: Vec<String> = typed.iter().map(|word| word.to_string()).collect();
        door(&args, || known(&crate::Cli::command()))
    }

    fn says(message: &str) -> Door {
        Door::Front(Asked { which: Which::New, model: None, first: Some(message.into()), options: Vec::new(), print: false })
    }

    #[test]
    fn every_row_of_what_a_person_can_type() {
        let front = |which, model: Option<&str>, first: Option<&str>| Door::Front(Asked { which, model: model.map(Into::into), first: first.map(Into::into), options: Vec::new(), print: false });
        assert_eq!(open(&[]), front(Which::New, None, None));
        assert_eq!(open(&["repair the sum"]), says("repair the sum"));
        assert_eq!(open(&["repair", "the", "sum"]), says("repair the sum"));
        assert_eq!(open(&["--", "stop"]), says("stop"));
        assert_eq!(open(&["--", "--stop", "it"]), says("--stop it"));
        assert_eq!(open(&["-c"]), front(Which::Last, None, None));
        assert_eq!(open(&["-c", "and add a test"]), front(Which::Last, None, Some("and add a test")));
        assert_eq!(open(&["-r"]), front(Which::Choose(String::new()), None, None));
        assert_eq!(open(&["--resume", "the", "sum"]), front(Which::Choose("the sum".into()), None, None));
        assert_eq!(open(&["-m", "demo 8b"]), front(Which::New, Some("demo 8b"), None));
        assert_eq!(open(&["-c", "--model=demo", "go", "on"]), front(Which::Last, Some("demo"), Some("go on")));
    }

    #[test]
    fn sentences_go_to_eva_whatever_they_begin_with() {
        for sentence in ["what does this do", "why is it slow", "how do I start it", "can you help", "make it faster", "quick look at this", "sort the list", "wake up"] {
            let words: Vec<&str> = sentence.split(' ').collect();
            assert_eq!(open(&words), says(sentence));
        }
    }

    #[test]
    fn a_mistyped_command_is_never_sent() {
        let no = |typed: &[&str]| match open(typed) {
            Door::No(why) => why,
            other => panic!("{typed:?} is {other:?}"),
        };
        #[cfg(feature = "full")]
        assert_eq!(no(&["stup"]), "There is no command stup. Did you mean eva setup? To say it to Eva: eva -- stup");
        #[cfg(not(feature = "full"))]
        assert_eq!(no(&["doctr"]), "There is no command doctr. Did you mean eva doctor? To say it to Eva: eva -- doctr");
        assert_eq!(no(&["zebra"]), "There is no command zebra. To say it to Eva: eva -- zebra");
        #[cfg(feature = "full")]
        assert_eq!(no(&["modles", "list"]), "There is no command modles. Did you mean eva models list? To say it to Eva: eva \"modles list\"");
        #[cfg(not(feature = "full"))]
        assert_eq!(no(&["setings", "show"]), "There is no command setings. Did you mean eva settings show? To say it to Eva: eva \"setings show\"");
        #[cfg(feature = "full")]
        assert!(no(&["stup", "--server"]).contains("eva setup"));
        #[cfg(not(feature = "full"))]
        assert!(no(&["doctr", "--fix"]).contains("eva doctor"));
        assert!(no(&["fix", "the", "-v", "flag"]).ends_with("eva \"fix the -v flag\""));
        assert!(no(&["-m"]).contains("name of a model") && no(&["-c", "--server", "x"]).contains("--server"));
    }

    #[test]
    fn every_command_and_every_option_reaches_the_command_line_as_before() {
        for known in known(&crate::Cli::command()) {
            assert_eq!(open(&[&known.name]), Door::Command, "{}", known.name);
            assert_eq!(open(&[&known.name, "a", "b"]), Door::Command, "{}", known.name);
        }
        for option in ["--json", "--help", "-V", "-h", "--version"] {
            assert_eq!(open(&[option]), Door::Command);
        }
    }

    #[test]
    fn the_options_people_know_open_the_conversation_and_reach_eva_run() {
        let front = |typed: &[&str]| match open(typed) {
            Door::Front(asked) => asked,
            other => panic!("{typed:?} is {other:?}"),
        };
        assert_eq!(front(&["--preset=coding", "--no-workers"]).options, ["--preset", "coding", "--no-workers"]);
        assert!(matches!(open(&["--preset", "coding", "-m", "other"]), Door::No(_)));
        assert!(matches!(open(&["--preset", "coding", "-c"]), Door::No(_)));
        for word in ["--yolo", "--dangerously-skip-permissions", "--bypass"] {
            assert_eq!(front(&[word]).options, ["--yolo"]);
            assert_eq!(front(&["repair the sum", word]), front(&[word, "repair", "the", "sum"]));
            assert_eq!(front(&["-c", word]).which, Which::Last);
        }
        let all = front(&["-p", "--effort=high", "--add-dir", "../lib", "--max-turns", "9", "--output-format", "stream-json", "what is this"]);
        let run = ["eva", "run", "--thinking", "high", "--add-dir", "../lib", "--max-steps", "9", "--output-format", "stream-json", "--", "what is this"];
        assert_eq!(to_run(&all).unwrap(), run);
        assert_eq!(to_run(&front(&["-p", "--yolo"])).unwrap(), ["eva", "run", "--yolo"], "the message comes from the pipe");
        assert_eq!(to_run(&front(&["-p", "-r", "ID", "--json"])).unwrap(), ["eva", "run", "--session", "ID", "--json"]);
        // Each of them is an option of `eva run`, by the name that is passed on.
        let options = crate::Cli::command().find_subcommand("run").unwrap().get_arguments().filter_map(|arg| arg.get_long()).map(|name| format!("--{name}")).collect::<Vec<_>>();
        assert!(OPTIONS.iter().all(|(_, own, _)| options.iter().any(|known| known == own)), "{options:?}");
        assert!(matches!(open(&["--file", "x.png", "look"]), Door::No(why) if why.contains("eva -p")));
        for typed in [&["-p", "repair the sum", "--harness", "codex"][..], &["-p", "--harness=codex", "repair the sum"]] {
            assert!(matches!(open(typed), Door::No(why) if why.contains("does not know --harness")), "{typed:?}");
        }
        assert_eq!(front(&["-p", "what", "does", "--stop", "do"]).first.as_deref(), Some("what does --stop do"));
        assert!(matches!(open(&["--effort"]), Door::No(_)) && matches!(open(&["--yolo=1"]), Door::Command));
        assert!(matches!(open(&["setings", "--yolo"]), Door::No(why) if why.contains("eva settings")));
    }

    #[test]
    fn permission_choices_reach_both_shortcuts_and_stop_at_the_message_separator() {
        use clap::Parser;
        for mode in ["smart", "edits", "changes", "everything"] {
            let Door::Front(asked) = open(&["--ask", mode, "check this"]) else { panic!() };
            assert_eq!(open(&["check this", &format!("--ask={mode}")]), Door::Front(asked.clone()));
            assert!(crate::chat::ChatArgs::typed(&asked.options).unwrap().common.ask.is_some());
            assert_eq!(to_run(&asked).unwrap(), ["eva", "run", "--ask", mode, "--", "check this"]);
        }
        for extra in ["--yolo", "--bypass", "--dangerously-skip-permissions", "--ask=smart"] {
            let Door::Front(asked) = open(&["--ask=everything", extra, "check this"]) else { panic!() };
            assert!(crate::chat::ChatArgs::typed(&asked.options).is_err());
            assert!(crate::Cli::try_parse_from(to_run(&asked).unwrap()).is_err());
        }
        assert!(matches!(open(&["--ask"]), Door::No(_)));
        assert_eq!(open(&["--", "explain", "--ask", "smart"]), says("explain --ask smart"));
    }

    #[test]
    fn without_a_terminal_a_message_is_a_run() {
        let Door::Front(asked) = open(&["-c", "-m", "demo", "go on"]) else { panic!() };
        assert_eq!(to_run(&asked).unwrap(), ["eva", "run", "--continue", "--model", "demo", "--", "go on"]);
        assert_eq!(to_run(&Asked { first: None, ..asked }), None);
    }

    #[test]
    fn help_options_cover_every_bare_eva_option_and_unknown_points_there() {
        let text: String = HELP_OPTIONS.iter().map(|(flag, desc)| format!("{flag} {desc}\n")).collect();
        for (typed, own, _) in OPTIONS {
            assert!(text.contains(typed), "HELP_OPTIONS missing {typed}");
            assert!(text.contains(own), "HELP_OPTIONS missing {own}");
        }
        for flag in ["-c", "--continue", "-r", "--resume", "-m", "--model", "-p", "--print", "--"] {
            assert!(text.contains(flag), "HELP_OPTIONS missing {flag}");
        }
        let Door::No(why) = open(&["-p", "--lane", "demo", "hi"]) else { panic!() };
        assert!(why.contains("eva help all") && !why.contains("eva chat --help"), "{why}");
    }
}

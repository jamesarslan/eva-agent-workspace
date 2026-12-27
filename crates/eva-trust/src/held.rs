//! What the person's answer means for the programs that Eva starts in a folder.
use std::path::Path;

use crate::{canonical, look, standing, Brought, Found, Standing, Tool};

/// The folder in Eva's data folder that a sandboxed OMP may read.
const OMP_SETTINGS: &str = "omp-settings";
/// The settings file with which OMP starts without what a folder brings.
const WITHOUT: &str = "no-folder-programs";

/// Add the switches that make `tool` leave out what this folder brings, when the person did not
/// trust it. Returns what that is. An error means that the tool must not start.
pub fn leave_out(data: &Path, tool: Tool, folder: &Path, args: &mut Vec<String>) -> Result<Option<Found>, String> {
    let Some(found) = held(data, folder, tool) else {
        if tool == Tool::Codex && standing(data, folder) == Standing::Trusted && !look(folder).of(Tool::Codex).is_empty() {
            codex_hears(args, codex_with(folder));
        }
        // OMP looks for servers in many places. Where Eva found none, it need not look either.
        let home = crate::home_dir().is_some_and(|home| canonical(&home) == canonical(folder));
        if tool == Tool::Omp && !home && !look(folder).items.iter().any(|item| starts(tool, item)) {
            args.extend(omp_settings(data, "no-folder-servers", &serde_json::json!({"mcp": {"enableProjectConfig": false}, "lsp": {"projectConfig": false}})).map_err(not_saved)?);
        }
        return Ok(None);
    };
    match tool {
        Tool::Claude => claude_without(folder, args),
        Tool::Codex => codex_hears(args, codex_without(folder)),
        Tool::Omp => {
            if let Some(what) = omp_follows(&canonical(folder)) {
                return Err(format!("OMP cannot leave out what this folder sets for it: {what}. Without your yes Eva does not start it here. To allow it, run eva trust yes in this folder, or choose another agent."));
            }
            args.extend(omp_without(data, folder).map_err(not_saved)?);
        }
        Tool::Agent => return Err(format!("This agent cannot leave out what this folder brings: {}. Without your yes Eva does not start it here. To allow it, run eva trust yes in this folder, or choose another agent.", found.words())),
        Tool::Eva | Tool::Gemini | Tool::Git => return Ok(None),
    }
    Ok(Some(found))
}

fn not_saved(e: std::io::Error) -> String {
    format!("Eva could not save the settings that keep this folder's programs off: {e}")
}

/// OMP also starts the MCP servers that a folder names for other tools. Only its settings stop that.
/// Without a yes it also starts beside the folder and goes there afterwards, because it takes a `.env`
/// and Bun's settings from where it starts.
fn omp_without(data: &Path, folder: &Path) -> std::io::Result<Vec<String>> {
    let settings = serde_json::json!({
        "mcp": {"enableProjectConfig": false},
        "lsp": {"projectConfig": false, "localBinaries": false},
        "commands": {"enableClaudeProject": false, "enableOpencodeProject": false},
        "debug": {"enabled": false},
    });
    let switches = ["--no-extensions", "--no-skills", "--no-rules"].map(String::from);
    let place = ["--cwd".into(), canonical(folder).to_string_lossy().into_owned()];
    Ok(switches.into_iter().chain(omp_settings(data, WITHOUT, &settings)?).chain(place).collect())
}

/// Where a tool with these switches has to start: in its folder, or beside it, as OMP does without a yes.
pub fn starts_in<'a>(args: &'a [String], folder: &'a Path) -> &'a Path {
    let beside = |arg: &'a String| Path::new(arg).parent().filter(|dir| dir.ends_with(OMP_SETTINGS) && arg.ends_with(&format!("{WITHOUT}.yml")));
    args.windows(2).filter(|pair| pair[0] == "--config").find_map(|pair| beside(&pair[1])).unwrap_or(folder)
}

/// Whether OMP cannot start in this folder without a yes, because a setting there cannot be left out.
pub fn omp_refuses(folder: &Path) -> bool { omp_follows(&canonical(folder)).is_some() }

/// The first thing in OMP's settings of this folder that names a program, or takes a question away,
/// and that no switch of OMP turns off. A word is enough: what it means there is OMP's to say.
fn omp_follows(folder: &Path) -> Option<String> {
    const WORDS: &[&str] = &[
        "eval", "python", "worktree", "ovnfs", "collab", "autoUpdate", "update", "autoCompress", "shellPath", "live", "apiKey", "urls", "webkitPath", "ida", "ghidra",
        "binja", "approval", "approvalMode", "patterns", "restrictedFolders", "direnv",
    ];
    ["config.yml", "settings.json"].into_iter().find_map(|name| {
        let path = folder.join(".omp").join(name);
        let text = match crate::scan::read_bounded(&path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(_) if path.exists() => return Some(format!(".omp/{name}")),
            Err(_) => return None,
        };
        let word = WORDS.iter().find(|word| text.split(|c: char| !c.is_alphanumeric()).any(|found| found == **word));
        // `!` runs a command for a value, and with `\` a word can be written in another way.
        let word = word.copied().or_else(|| text.contains(['!', '\\']).then_some("a command as a value"))?;
        Some(format!("{word} in .omp/{name}"))
    })
}

fn omp_dir(data: &Path) -> std::io::Result<std::path::PathBuf> {
    let dir = data.join(OMP_SETTINGS);
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
    make.create(&dir)?;
    Ok(dir)
}

/// Where OMP runs when it needs nothing of this folder, as in Chat: in a folder of Eva while the
/// person did not trust this one, because it takes settings from where it starts.
pub fn omp_beside(data: &Path, folder: &Path) -> Result<Option<std::path::PathBuf>, String> {
    held(data, folder, Tool::Omp).map(|_| omp_dir(data).map_err(not_saved)).transpose()
}

/// One more settings file for OMP. It counts beside others that are named.
fn omp_settings(data: &Path, name: &str, settings: &serde_json::Value) -> std::io::Result<[String; 2]> {
    let dir = omp_dir(data)?;
    let path = dir.join(format!("{name}.yml"));
    // JSON is valid YAML, which is what OMP reads. Two sessions can start at the same time.
    let text = settings.to_string();
    if std::fs::read_to_string(&path).ok().as_ref() != Some(&text) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let new = dir.join(format!("{name}.{}.{}", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::write(&new, text)?;
        std::fs::rename(&new, &path)?;
    }
    Ok(["--config".into(), path.to_string_lossy().into_owned()])
}

/// What `tool` has to leave out in this folder, because the person did not trust it. `None` means
/// that it brings nothing for this tool, or that the person trusts it.
pub fn held(data: &Path, folder: &Path, tool: Tool) -> Option<Found> {
    let found = match standing(data, folder) {
        Standing::Nothing | Standing::Trusted => return None,
        Standing::Without => look(folder),
        Standing::New(found) => found,
    };
    // OMP also reads what a folder brings for the other tools.
    let counts = |item: &Brought| starts(tool, item);
    let items: Vec<Brought> = found.items.into_iter().filter(counts).collect();
    (!items.is_empty()).then_some(Found { items, ..found })
}

/// Whether this tool would start it by itself. What stands in `.eva` is a list for other tools: Eva
/// starts none of it, and OMP does not read it.
pub(crate) fn starts(tool: Tool, item: &Brought) -> bool {
    match item.tool {
        Tool::Eva => false,
        own if own == tool => true,
        Tool::Git => false,
        Tool::Agent => false,
        _ => matches!(tool, Tool::Omp | Tool::Agent),
    }
}

/// They belong to `exec` and stand right behind it, because what Eva adds later looks for that word
/// at the beginning.
fn codex_hears(args: &mut Vec<String>, told: Vec<String>) {
    let at = usize::from(args.first().is_some_and(|word| word == "exec"));
    args.splice(at..at, told);
}

/// Switches for the Git command with which Eva makes a work copy of this folder. Without a yes it runs
/// no hook. A filter still runs: without it the files of the copy would be wrong.
pub fn git_without(data: &Path, folder: &Path) -> &'static [&'static str] {
    match standing(data, folder) {
        Standing::Nothing | Standing::Trusted => &[],
        Standing::Without | Standing::New(_) => &["-c", "core.hooksPath=/dev/null"],
    }
}

/// The switches that make Claude Code leave out what the folder brings. It then does not read
/// `CLAUDE.md` either, so it gets the text. Of two added system prompts it would read only the last.
fn claude_without(folder: &Path, args: &mut Vec<String>) {
    args.extend(["--setting-sources", "user", "--strict-mcp-config"].map(String::from));
    let text = ["CLAUDE.md", ".claude/CLAUDE.md", "AGENTS.md"].into_iter().find_map(|name| {
        let place = canonical(&folder.join(name));
        let text = place.starts_with(canonical(folder)).then(|| crate::scan::read_bounded(&place).ok()).flatten()?;
        Some((name, String::from_utf8(text).ok()?))
    });
    if let Some((name, text)) = text {
        let end = text.char_indices().nth(60_000).map_or(text.len(), |(at, _)| at);
        let text = format!("{name} of this project says:\n\n{}", &text[..end]);
        const ADDED: &str = "--append-system-prompt";
        match args.iter().position(|arg| arg == ADDED).and_then(|at| args.get_mut(at + 1)) {
            Some(prompt) => prompt.push_str(&format!("\n\n{text}")),
            None => args.extend([ADDED.into(), text]),
        }
    }
}

/// Codex starts nothing in a folder that it does not know. This also holds where the person said
/// yes in Codex and no in Eva, for this folder, one above it or the project that it is a copy of.
fn codex_without(folder: &Path) -> Vec<String> {
    codex_told(&codex_places(folder), "untrusted")
}

/// Codex goes by its own answer about a folder, and Eva starts it where it cannot ask. So it hears
/// the answer that the person gave in Eva, for this run only and in the setting that Codex has for
/// it. Codex still wants its own look at each hook, and a no that somebody gave in Codex stays a no.
fn codex_with(folder: &Path) -> Vec<String> {
    let places = codex_places(folder);
    let home = std::env::var_os("CODEX_HOME").filter(|home| !home.is_empty()).map(std::path::PathBuf::from)
        .or_else(|| Some(crate::home_dir()?.join(".codex")));
    let own = home.and_then(|home| std::fs::read_to_string(home.join("config.toml")).ok()).and_then(|text| text.parse::<toml::Table>().ok());
    if places.iter().any(|place| own.as_ref().is_some_and(|own| codex_refuses(own, place))) { return Vec::new(); }
    codex_told(&places, "trusted")
}

pub(crate) fn codex_refuses(own: &toml::Table, place: &Path) -> bool {
    let projects = own.get("projects").and_then(toml::Value::as_table);
    projects.into_iter().flatten().any(|(name, says)| canonical(Path::new(name)) == *place && says.get("trust_level").and_then(toml::Value::as_str) == Some("untrusted"))
}

/// Where Codex looks for its answer about a folder.
fn codex_places(folder: &Path) -> Vec<std::path::PathBuf> {
    let folder = canonical(folder);
    let mut places: Vec<_> = folder.ancestors().take(1).map(Path::to_path_buf).collect();
    if let Some(root) = folder.ancestors().find(|place| place.join(".git").exists()) {
        places.extend([Some(root.to_path_buf()), crate::git::main_folder(root)].into_iter().flatten());
    }
    places.sort();
    places.dedup();
    places
}

fn codex_told(places: &[std::path::PathBuf], level: &str) -> Vec<String> {
    // A table, because Codex cuts a longer name at every dot.
    let each = |place: &std::path::PathBuf| format!("{}={{trust_level=\"{level}\"}}", serde_json::Value::from(place.to_string_lossy()));
    vec!["-c".into(), format!("projects={{{}}}", places.iter().map(each).collect::<Vec<_>>().join(","))]
}

/// One line for whoever watches the work.
pub fn left_out(found: &Found) -> String {
    format!("{} Eva works without them. To allow them, run eva trust yes in this folder.", crate::ask::says(found))
}

/// Whether this command could start a program that Git settings of a folder name: of this one, or of
/// another repository that the command names, and that the person did not trust.
pub fn git_starts(data: &Path, folder: &Path, line: &str) -> bool {
    let Some(only_reads) = git_reads(line) else { return false };
    let starts = |place: &Path, item: &Brought| item.tool == Tool::Git && (!only_reads || on_reading(place, &item.what));
    let brings = |place: &Path| match standing(data, place) {
        Standing::Nothing | Standing::Trusted => false,
        Standing::Without => look(place).items.iter().any(|item| starts(place, item)),
        Standing::New(found) => found.items.iter().any(|item| starts(place, item)),
    };
    let root = |place: &Path| place.ancestors().find(|up| up.join(".git").exists() || crate::git::is_bare(up)).map(Path::to_path_buf);
    let own = root(&canonical(folder));
    let mut others = Vec::new();
    let mut places = vec![canonical(folder)];
    for word in line.split(|c: char| c.is_whitespace() || "\"'`;|&()=<>".contains(c)).filter(|word| !word.is_empty() && !word.starts_with('-')) {
        let path = word.strip_prefix("~/").and_then(|rest| Some(crate::home_dir()?.join(rest))).unwrap_or_else(|| word.into());
        for place in places.iter().map(|place| canonical(&place.join(&path))).filter(|place| place.is_dir()).collect::<Vec<_>>() {
            let other = root(&place).filter(|other| Some(other) != own.as_ref() && own.as_ref().is_none_or(|own| !other.starts_with(own.join(".git"))));
            others.extend(other.filter(|other| !others.contains(other)));
            if places.len() < 20 && !places.contains(&place) {
                places.push(place);
            }
        }
    }
    let bare = |place: &Path| !place.join(".git").exists() && crate::git::bare(place).iter().any(|item| starts(place, item));
    brings(folder) || others.iter().any(|place| brings(place) || bare(place))
}

/// Whether the Git commands in a line only look. `None` when it has none.
fn git_reads(line: &str) -> Option<bool> {
    const LOOKS: &[&str] = &[
        "status", "diff", "log", "show", "blame", "ls-files", "ls-tree", "rev-parse", "rev-list", "describe", "shortlog", "cat-file", "grep", "version", "help",
        "--version", "--help", "config", "check-ignore", "merge-base", "name-rev", "for-each-ref",
    ];
    // Words that may stand before a program.
    const BEFORE: &[&str] = &["env", "command", "sudo", "doas", "time", "nohup", "exec", "xargs", "then", "do", "else", "if", "while", "nice", "timeout", "find", "!", "{", "which", "type"];
    let line = line.replace("\"git\"", "git").replace("'git'", "git");
    let mut spaced = String::new();
    for c in line.chars() {
        if "\"'`;|&()\n".contains(c) { spaced.push_str(" | ") } else { spaced.push(c) }
    }
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let mut found = None;
    for (at, word) in words.iter().enumerate() {
        let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
        if !matches!(name.rsplit('=').next(), Some("git" | "git.exe")) {
            continue;
        }
        let begin = words[..at].iter().rposition(|word| *word == "|").map_or(0, |bar| bar + 1);
        let lead = words[begin..=at].iter().position(|word| !word.contains('=')).map_or(at, |first| begin + first);
        let starts = lead == at || BEFORE.contains(&words[lead]);
        let mut rest = words[at + 1..].iter();
        let mut does = rest.next();
        while let Some(option) = does.filter(|word| word.starts_with('-') && !LOOKS.contains(word)) {
            does = if matches!(*option, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace") { rest.nth(1) } else { rest.next() };
        }
        // `G=git`, `$(command -v git) commit`: what it does stands somewhere else.
        let elsewhere = name.contains('=') || matches!(words[lead], "which" | "type") || at > 0 && words[at - 1] == "-v";
        if starts || elsewhere {
            let looks = !elsewhere && does.is_some_and(|does| LOOKS.contains(does));
            found = Some(found.unwrap_or(true) && looks);
        }
    }
    found
}

/// Whether a Git command that only looks starts this too.
fn on_reading(place: &Path, what: &str) -> bool {
    if let Some(hook) = what.strip_prefix("hook: ") {
        return hook.starts_with("post-index-change");
    }
    let Some((key, value)) = what.strip_prefix("git ").and_then(|rest| rest.split_once(": ")) else { return true };
    if key == "core.hookspath" {
        return place.join(value).join("post-index-change").exists();
    }
    const NOT_NOW: &[&str] = &["alias.", "credential.", "merge.", "mergetool.", "difftool.", "core.editor", "core.askpass", "sequence.", "trailer.", "submodule.", "interactive."];
    !NOT_NOW.iter().any(|start| key.starts_with(start))
}

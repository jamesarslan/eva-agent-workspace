//! The repository of the command-line agent, made from this workspace by one command.
//!
//! This workspace stays the only source. The command takes `eva-cli` without its feature `full`,
//! the crates that this build needs, and the files in `dist-notes/agent`. Nothing is edited there
//! by hand: a change is made here and the command runs again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use toml_edit::{value, Array, DocumentMut, Item, TableLike};

use crate::notices::{notices_of, NOTICES_FILENAME};
use crate::runner::{CommandRunner, CommandSpec};

/// The package that the repository is about, and the feature that it is built without.
const PACKAGE: &str = "eva-cli";
const FULL: &str = "full";
const WITH_FULL: &str = "#[cfg(feature = \"full\")]";
const TESTS_WITH_FULL: &str = "#[cfg(all(test, feature = \"full\"))]";
const WITHOUT_FULL: &str = "#[cfg(not(feature = \"full\"))]";
const FILE_WITH_FULL: &str = "#![cfg(feature = \"full\")]";

/// Files that only the new repository has. `github/` becomes `.github/`.
const OWN_FILES: &str = "dist-notes/agent/";
/// Files of this workspace that are the same there.
const SAME_FILES: &[&str] = &["LICENSE", "CODE_OF_CONDUCT.md"];
/// Says where a folder came from. Only a folder with this file, or an empty one, is written over.
pub const MARK: &str = "MADE-FROM.txt";
/// A picture for the README goes along as it is.
const PICTURE: &str = ".png";
/// Stands for the owner and the name of the new repository in the files of `dist-notes/agent`.
const PLACE: &str = "@REPOSITORY@";
const DEPENDENCIES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

type Files = BTreeMap<String, Vec<u8>>;

/// Write the repository called `repository` (`owner/name`) into the folder `out`. Returns the
/// crates in it.
pub fn make(root: &Path, runner: &dyn CommandRunner, repository: &str, out: &Path) -> Result<Vec<String>, String> {
    check_name(repository)?;
    let changed = git(root, runner, &["status", "--porcelain"])?;
    if !changed.trim().is_empty() {
        return Err("This workspace has changes that are not committed. Commit them first, so that the new repository can name the commit it is made from.".into());
    }
    let commit = git(root, runner, &["rev-parse", "HEAD"])?;
    let tracked: Vec<String> = git(root, runner, &["ls-files", "-z"])?.split('\0').filter(|p| !p.is_empty()).map(Into::into).collect();

    let (mut files, crates) = collect(root, &tracked, repository)?;
    let version = crate::read_eva_version(root)?;
    files.insert(MARK.into(), made_from(&version, commit.trim()).into_bytes());
    empty(out)?;
    write(out, &files, &executables(root, runner)?)?;

    // The versions stay the ones of this workspace. Cargo only takes out what is not needed.
    cargo(out, runner, &["metadata", "--format-version", "1", "--offline", "--no-deps"])?;
    let metadata = cargo(out, runner, &["metadata", "--format-version", "1"])?;
    same_versions(&files["Cargo.lock"], &fs::read(out.join("Cargo.lock")).map_err(|e| e.to_string())?)?;
    let tree = ["tree", "--locked", "--target", "all", "--edges", "normal", "--prefix", "none", "--format", "{p}", "--package", "eva-cli"];
    let tree = cargo(out, runner, &tree)?;
    let mut notices = notices_of(&["eva"], &metadata, &tree, "Linux, macOS and Windows")?
        .replace("programs in this bundle (eva, eva-d, wb and eva-evals)", "program `eva`")
        .replace("for the target Linux", "for Linux");
    // Code of others inside a crate of Eva has its notice beside it.
    for (path, text) in files.iter().filter(|(path, _)| path.rsplit('/').next().is_some_and(|name| name.starts_with("NOTICE"))) {
        notices.push_str(&format!("\n{}\n{path}\n\n{}", "=".repeat(80), String::from_utf8_lossy(text)));
    }
    fs::write(out.join(NOTICES_FILENAME), notices).map_err(|e| format!("{NOTICES_FILENAME}: {e}"))?;
    Ok(crates.into_iter().collect())
}

fn check_name(repository: &str) -> Result<(), String> {
    let plain = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    match repository.split_once('/') {
        Some((owner, name)) if plain(owner) && plain(name) => Ok(()),
        _ => Err(format!("\"{repository}\" is not a repository. Write owner/name.")),
    }
}

fn made_from(version: &str, commit: &str) -> String {
    format!(
        "This repository is made by a command from the Eva workspace, which is its only source:\n\
         https://github.com/jamesarslan/eva-agent-workspace\n\n\
         Version: {version}\nCommit:  {commit}\nCommand: cargo run -p xtask -- agent-repo\n\n\
         A change made only here is lost when the command runs again.\n"
    )
}

fn run(cwd: &Path, runner: &dyn CommandRunner, program: &str, args: &[&str]) -> Result<String, String> {
    let spec = CommandSpec {
        program: program.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
    };
    let done = runner.run(&spec)?;
    if done.success() {
        return Ok(done.stdout);
    }
    Err(format!("`{program} {}` failed: {}", args[0], done.stderr.trim()))
}

fn git(root: &Path, runner: &dyn CommandRunner, args: &[&str]) -> Result<String, String> {
    run(root, runner, "git", args)
}

fn cargo(out: &Path, runner: &dyn CommandRunner, args: &[&str]) -> Result<String, String> {
    run(out, runner, "cargo", args)
}

/// The files that Git keeps as programs.
fn executables(root: &Path, runner: &dyn CommandRunner) -> Result<BTreeSet<String>, String> {
    let list = git(root, runner, &["ls-files", "-s"])?;
    let programs = list.lines().filter(|line| line.starts_with("100755"));
    Ok(programs.filter_map(|line| line.split_once('\t')).map(|(_, path)| renamed(path)).collect())
}

/// The place of a file of this workspace in the new repository.
fn renamed(path: &str) -> String {
    match path.strip_prefix(OWN_FILES) {
        Some(name @ ("gitignore" | "gitattributes" | "gitleaks.toml")) => format!(".{name}"),
        Some(own) => own.strip_prefix("github/").map_or_else(|| own.into(), |rest| format!(".github/{rest}")),
        None => path.into(),
    }
}

/// A mark such as `@PLACE@` that nothing has replaced.
fn mark_left(text: &str) -> Option<String> {
    let name = |part: &&str| part.len() > 2 && part.bytes().all(|b| b.is_ascii_uppercase() || b"-_".contains(&b));
    let parts: Vec<&str> = text.split('@').collect();
    parts.get(1..parts.len() - 1)?.iter().find(|part| name(part)).map(|part| format!("@{part}@"))
}

/// Every file of the new repository but the notices, and the names of its crates.
pub fn collect(root: &Path, tracked: &[String], repository: &str) -> Result<(Files, BTreeSet<String>), String> {
    let read = |path: &str| fs::read(root.join(path)).map_err(|e| format!("{path}: {e}"));
    let text = |path: &str| String::from_utf8(read(path)?).map_err(|_| format!("{path} is not text."));

    let crates = needed(&|name| text(&format!("crates/{name}/Cargo.toml")))?;
    let mut files = Files::new();
    for path in tracked {
        let of_crate = path.strip_prefix("crates/").and_then(|rest| rest.split('/').next());
        let own = path.starts_with(OWN_FILES);
        if own && path.ends_with(PICTURE) {
            files.insert(renamed(path), read(path)?);
        } else if own {
            let content = text(path)?.replace(PLACE, repository);
            if let Some(mark) = mark_left(&content) {
                return Err(format!("{path}: {mark} still waits for its words."));
            }
            files.insert(renamed(path), content.into_bytes());
        } else if SAME_FILES.contains(&path.as_str()) || path == "Cargo.lock" || of_crate.is_some_and(|name| crates.contains(name)) {
            files.insert(path.clone(), read(path)?);
        }
    }
    if !files.contains_key("README.md") || !files.contains_key("LICENSE") {
        return Err(format!("The new repository needs a README.md in {OWN_FILES} and the LICENSE of this workspace."));
    }

    for name in &crates {
        let path = format!("crates/{name}/Cargo.toml");
        let plain = without_full(&text(&path)?).map_err(|e| format!("{path}: {e}"))?;
        files.insert(path, plain.into_bytes());
    }
    take_out_full(&mut files)?;
    files.insert("Cargo.toml".into(), workspace(&text("Cargo.toml")?, &crates, repository)?.into_bytes());
    Ok((files, crates))
}

/// `eva-cli` and every crate of this workspace that it needs without `full`, also for its tests
/// and on other systems.
fn needed(manifest: &dyn Fn(&str) -> Result<String, String>) -> Result<BTreeSet<String>, String> {
    let (mut found, mut open) = (BTreeSet::new(), vec![PACKAGE.to_string()]);
    while let Some(name) = open.pop() {
        if !found.insert(name.clone()) {
            continue;
        }
        let doc = parse(&manifest(&name)?).map_err(|e| format!("crates/{name}/Cargo.toml: {e}"))?;
        for table in tables(doc.as_table()) {
            for (_, wanted) in table.iter() {
                let Some(path) = wanted.get("path").and_then(Item::as_str) else { continue };
                if optional(wanted) {
                    continue;
                }
                let crate_name = path.strip_prefix("../").filter(|rest| !rest.contains(['/', '\\', '.']));
                let crate_name = crate_name.ok_or_else(|| format!("crates/{name}/Cargo.toml: {path} is not a crate beside this one."))?;
                open.push(crate_name.into());
            }
        }
    }
    Ok(found)
}

fn parse(manifest: &str) -> Result<DocumentMut, String> {
    manifest.parse::<DocumentMut>().map_err(|e| e.to_string())
}

fn optional(wanted: &Item) -> bool {
    wanted.get("optional").and_then(Item::as_bool) == Some(true)
}

/// Every table of dependencies, those of single systems too.
fn tables(doc: &dyn TableLike) -> Vec<&dyn TableLike> {
    let mut found: Vec<&dyn TableLike> = DEPENDENCIES.iter().filter_map(|name| doc.get(name)?.as_table_like()).collect();
    for (_, system) in doc.get("target").and_then(Item::as_table_like).into_iter().flat_map(|all| all.iter()) {
        found.extend(DEPENDENCIES.iter().filter_map(|name| system.get(name)?.as_table_like()));
    }
    found
}

/// The manifest without the feature `full` and what only it needs.
fn without_full(manifest: &str) -> Result<String, String> {
    let mut doc = parse(manifest)?;
    let Some(full) = doc.get("features").and_then(|all| all.get(FULL)) else {
        return Ok(manifest.into());
    };
    let wants = full.as_array().ok_or("the feature full is not a list")?;
    let extra: BTreeSet<String> = wants.iter().filter_map(|want| want.as_str()?.strip_prefix("dep:")).map(Into::into).collect();

    let drop_from = |table: &mut dyn TableLike| {
        for name in &extra {
            // What a test needs for itself is never optional, and stays.
            if table.get(name).is_some_and(optional) {
                table.remove(name);
            }
        }
    };
    for name in DEPENDENCIES {
        if let Some(table) = doc.get_mut(name).and_then(Item::as_table_like_mut) {
            drop_from(table);
        }
    }
    if let Some(systems) = doc.get_mut("target").and_then(Item::as_table_like_mut) {
        for (_, system) in systems.iter_mut() {
            for name in DEPENDENCIES {
                if let Some(table) = system.get_mut(name).and_then(Item::as_table_like_mut) {
                    drop_from(table);
                }
            }
        }
    }
    let features = doc["features"].as_table_like_mut().ok_or("the features are not a table")?;
    features.remove(FULL);
    if let Some(usual) = features.get_mut("default").and_then(Item::as_array_mut) {
        usual.retain(|name| name.as_str() != Some(FULL));
    }
    if features.iter().all(|(name, on)| name == "default" && on.as_array().is_some_and(Array::is_empty)) {
        doc.remove("features");
    }
    for kind in ["bin", "test", "example", "bench"] {
        if let Some(all) = doc.get_mut(kind).and_then(Item::as_array_of_tables_mut) {
            all.retain(|one| !needs_full(one));
        }
    }
    Ok(doc.to_string())
}

fn needs_full(target: &toml_edit::Table) -> bool {
    let needs = target.get("required-features").and_then(Item::as_array);
    needs.is_some_and(|all| all.iter().any(|name| name.as_str() == Some(FULL)))
}

/// The manifest of the workspace with these crates only, and the address of the new repository.
fn workspace(manifest: &str, crates: &BTreeSet<String>, repository: &str) -> Result<String, String> {
    let mut doc = parse(manifest)?;
    let mut members = Array::new();
    for name in crates {
        members.push(format!("crates/{name}"));
        members.iter_mut().last().into_iter().for_each(|one| one.decor_mut().set_prefix("\n    "));
    }
    members.set_trailing_comma(true);
    members.set_trailing("\n");
    let space = doc["workspace"].as_table_mut().ok_or("the manifest has no workspace")?;
    space["members"] = value(members);
    let address = format!("https://github.com/{repository}");
    space["package"]["repository"] = value(&address);
    space["package"]["homepage"] = value(&address);
    Ok(doc.to_string())
}

/// Take the code that only `full` has out of the sources of `eva-cli`, with the files of its
/// modules.
fn take_out_full(files: &mut Files) -> Result<(), String> {
    let source = format!("crates/{PACKAGE}/");
    let paths: Vec<String> = files.keys().filter(|path| path.starts_with(&source) && path.ends_with(".rs")).cloned().collect();
    let mut gone = Vec::new();
    for path in paths {
        let text = String::from_utf8(files[&path].clone()).map_err(|_| format!("{path} is not text."))?;
        // Git may give the files with Windows line ends.
        let text = text.replace("\r\n", "\n");
        if text.lines().next() == Some(FILE_WITH_FULL) {
            files.remove(&path);
            continue;
        }
        let (kept, modules) = strip(&text).map_err(|e| format!("{path}: {e}"))?;
        let folder = module_folder(&path);
        gone.extend(modules.into_iter().map(|name| format!("{folder}/{name}")));
        if kept != text {
            files.insert(path, kept.into_bytes());
        }
    }
    files.retain(|path, _| !gone.iter().any(|module| path.strip_prefix(module.as_str()).is_some_and(|rest| rest == ".rs" || rest.starts_with('/'))));
    // Programs with a file of their own that only `full` builds.
    let manifest = String::from_utf8_lossy(&files[&format!("{source}Cargo.toml")]).into_owned();
    let doc = parse(&manifest)?;
    let named: BTreeSet<String> = doc.get("bin").and_then(Item::as_array_of_tables).into_iter().flatten()
        .filter_map(|bin| Some(format!("{source}{}", bin.get("path")?.as_str()?))).collect();
    let programs = format!("{source}src/bin/");
    files.retain(|path, _| !path.starts_with(&programs) || named.contains(path));
    Ok(())
}

/// The folder in which the modules of a source file lie.
fn module_folder(path: &str) -> String {
    let (folder, file) = path.rsplit_once('/').unwrap_or(("", path));
    match file {
        "main.rs" | "lib.rs" | "mod.rs" => folder.into(),
        _ => path.trim_end_matches(".rs").into(),
    }
}

/// Rust code without every item under `#[cfg(feature = "full")]`, and the names of the modules
/// among them. What is cut wrongly does not build.
fn strip(text: &str) -> Result<(String, Vec<String>), String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let (mut kept, mut modules, mut at) = (String::with_capacity(text.len()), Vec::new(), 0);
    while at < lines.len() {
        match lines[at].trim() {
            WITHOUT_FULL => at += 1,
            WITH_FULL | TESTS_WITH_FULL => {
                // Outer documentation and attributes can come before the feature check.
                // Leaving them behind can annotate the next item or break the standalone build.
                for line in lines[..at].iter().rev() {
                    let text = line.trim();
                    let doc = text.starts_with("///") && !text.starts_with("////");
                    let attr = text.starts_with("#[") && text.ends_with(']');
                    if !(doc || attr) || !kept.ends_with(*line) {
                        break;
                    }
                    kept.truncate(kept.len() - line.len());
                }
                let (first, end) = item(&lines, at + 1).ok_or(format!("line {}: what stands under the feature full does not end.", at + 1))?;
                let words = lines[first].trim();
                if words.ends_with(';') && words.split(' ').any(|word| word == "mod") {
                    modules.extend(words.trim_end_matches(';').rsplit(' ').next().map(String::from));
                }
                at = end + 1;
            }
            other if other.contains("feature = \"full\"") => {
                return Err(format!("line {} uses the feature full in a form that cannot be taken out.", at + 1));
            }
            _ => {
                kept.push_str(lines[at]);
                at += 1;
            }
        }
    }
    Ok((kept, modules))
}

/// The first line of the item that begins at `from`, after its comments and attributes, and its
/// last line.
fn item(lines: &[&str], from: usize) -> Option<(usize, usize)> {
    let mut code = Code::default();
    let mut first = from;
    loop {
        let words = lines.get(first)?.trim();
        let before = words.is_empty() || words.starts_with("//") || words.starts_with("#[") || code.depth > 0;
        if !before {
            break;
        }
        code.read(lines[first]);
        first += 1;
    }
    let words = lines[first].split(|c: char| !c.is_alphanumeric() && c != '_').filter(|word| !word.is_empty());
    let begins: Vec<&str> = words.skip_while(|word| ["pub", "crate", "super"].contains(word)).take(2).collect();
    let is = |names: &[&str]| begins.iter().any(|word| names.contains(word));
    let ends: &[char] = if is(&["fn", "impl", "struct", "enum", "trait", "mod"]) {
        &[';', '}']
    } else if begins.first().is_some_and(|word| ["let", "use", "const", "static", "type"].contains(word)) {
        &[';']
    } else {
        &[';', ',', '}']
    };
    for (at, line) in lines.iter().enumerate().skip(first) {
        let last = code.read(line);
        let goes_on = lines.get(at + 1).is_some_and(|next| ["else", "."].iter().any(|start| next.trim_start().starts_with(start)));
        if code.depth == 0 && !goes_on && last.is_some_and(|last| ends.contains(&last)) {
            return Some((first, at));
        }
    }
    None
}

/// Reads Rust code line by line and knows how many brackets are open, outside of texts and comments.
#[derive(Default)]
struct Code {
    depth: i32,
    /// Inside a text: what ends it, and whether a backslash hides the next sign.
    text: Option<(String, bool)>,
    comment: bool,
}

impl Code {
    /// The last sign of code in this line.
    fn read(&mut self, line: &str) -> Option<char> {
        let (mut rest, mut last) = (line, None);
        while let Some(sign) = rest.chars().next() {
            if let Some((end, hides)) = &self.text {
                if *hides && sign == '\\' {
                    rest = rest[1..].get(1..).unwrap_or_default();
                } else if let Some(after) = rest.strip_prefix(end.as_str()) {
                    (rest, last, self.text) = (after, Some('"'), None);
                } else {
                    rest = &rest[sign.len_utf8()..];
                }
                continue;
            }
            if self.comment {
                match rest.split_once("*/") {
                    Some((_, after)) => (rest, self.comment) = (after, false),
                    None => return last,
                }
                continue;
            }
            if rest.starts_with("//") {
                return last;
            }
            if let Some(after) = rest.strip_prefix("/*") {
                (rest, self.comment) = (after, true);
                continue;
            }
            let marks = rest[1.min(rest.len())..].chars().take_while(|c| *c == '#').count();
            if sign == 'r' && rest[1 + marks..].starts_with('"') && !last.is_some_and(|c: char| c.is_alphanumeric() || c == '_') {
                self.text = Some((format!("\"{}", "#".repeat(marks)), false));
                rest = &rest[marks + 2..];
                continue;
            }
            if sign == '"' {
                (self.text, rest) = (Some(("\"".into(), true)), &rest[1..]);
                continue;
            }
            if let Some(after) = rest.strip_prefix('\'') {
                // One letter such as '{' or '\'', and not a lifetime such as 'a.
                let mut signs = after.char_indices();
                let end = match signs.next() {
                    Some((_, '\\')) => after.char_indices().skip(2).find(|(_, c)| *c == '\'').map(|(at, _)| at),
                    _ => signs.next().filter(|(_, c)| *c == '\'').map(|(at, _)| at),
                };
                (rest, last) = (end.map_or(after, |at| &after[at + 1..]), Some('\''));
                continue;
            }
            match sign {
                '(' | '[' | '{' => self.depth += 1,
                ')' | ']' | '}' => self.depth -= 1,
                _ => {}
            }
            if !sign.is_whitespace() {
                last = Some(sign);
            }
            rest = &rest[sign.len_utf8()..];
        }
        last
    }
}

/// Make room in `out`, but never in a folder that this command did not write.
fn empty(out: &Path) -> Result<(), String> {
    let say = |e: std::io::Error| format!("{}: {e}", out.display());
    fs::create_dir_all(out).map_err(say)?;
    let there: Vec<PathBuf> = fs::read_dir(out).map_err(say)?.flatten().map(|entry| entry.path()).collect();
    let others: Vec<&PathBuf> = there.iter().filter(|path| path.file_name().is_some_and(|name| name != ".git")).collect();
    if !others.is_empty() && !out.join(MARK).is_file() {
        return Err(format!("{} holds other files. Name an empty folder, or one that this command made.", out.display()));
    }
    for path in others {
        // A link is removed, not followed.
        let folder = path.symlink_metadata().map_err(say)?.is_dir();
        if folder { fs::remove_dir_all(path) } else { fs::remove_file(path) }.map_err(say)?;
    }
    Ok(())
}

fn write(out: &Path, files: &Files, programs: &BTreeSet<String>) -> Result<(), String> {
    for (name, content) in files {
        if !Path::new(name).components().all(|part| matches!(part, Component::Normal(_))) {
            return Err(format!("{name} is not a place in the new repository."));
        }
        let path = out.join(name);
        let say = |e: std::io::Error| format!("{}: {e}", path.display());
        fs::create_dir_all(path.parent().unwrap_or(out)).map_err(say)?;
        fs::write(&path, content).map_err(say)?;
        #[cfg(unix)]
        if programs.contains(name) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).map_err(say)?;
        }
        #[cfg(not(unix))]
        let _ = programs;
    }
    Ok(())
}

/// Every package of the new `Cargo.lock` is in the one of this workspace, in the same version.
fn same_versions(before: &[u8], after: &[u8]) -> Result<(), String> {
    let packages = |lock: &[u8]| -> Result<BTreeSet<String>, String> {
        let doc = parse(&String::from_utf8_lossy(lock))?;
        let all = doc.get("package").and_then(Item::as_array_of_tables).ok_or("Cargo.lock lists no packages")?;
        let text = |one: &toml_edit::Table, key: &str| one.get(key).and_then(Item::as_str).unwrap_or_default().to_string();
        Ok(all.iter().map(|one| format!("{} {}", text(one, "name"), text(one, "version"))).collect())
    };
    let before = packages(before)?;
    match packages(after)?.difference(&before).next() {
        Some(other) => Err(format!("Cargo chose {other}, which this workspace does not use.")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_the_documentation_of_full_only_fields_and_functions() {
        let code = r#"//! Module docs.
struct Turn {
    /// Common field.
    busy: bool,
    /// Only in the app.
    /// Second line.
    #[cfg(feature = "full")]
    background: bool,
}
/// Sign out of a separate account.
#[allow(unused)]
#[cfg(feature = "full")]
fn leave() {}
/// Available everywhere.
#[cfg(not(feature = "full"))]
fn local() {}
"#;
        let want = "//! Module docs.\nstruct Turn {\n    /// Common field.\n    busy: bool,\n}\n/// Available everywhere.\nfn local() {}\n";
        assert_eq!(strip(code).unwrap().0, want);
        assert_eq!(strip(&code.replace('\n', "\r\n")).unwrap().0, want.replace('\n', "\r\n"));
    }

    #[test]
    fn what_only_the_whole_eva_has_is_cut_out() {
        let code = "mod a;\n#[cfg(feature = \"full\")]\nmod b;\n\nenum C {\n    /// One\n    One,\n    #[cfg(feature = \"full\")]\n    /// Two\n    #[command(hide = true)]\n    Two {\n        x: u8,\n    },\n}\n\nfn f() {\n    match c {\n        C::One => 1,\n        #[cfg(feature = \"full\")]\n        C::Two { x } => {\n            g(x)\n        }\n    }\n    #[cfg(not(feature = \"full\"))]\n    let y = 1;\n    #[cfg(feature = \"full\")]\n    let y = g(\n        1,\n    );\n}\n";
        let (kept, modules) = strip(code).unwrap();
        assert_eq!(kept, "mod a;\n\nenum C {\n    /// One\n    One,\n}\n\nfn f() {\n    match c {\n        C::One => 1,\n    }\n    let y = 1;\n}\n");
        assert_eq!(modules, ["b"]);
    }

    #[test]
    fn an_item_ends_where_rust_ends_it() {
        for item in [
            "    Some(a) => b\n        .c(),\n",
            "    if a {\n        b\n    } else {\n        c\n    }\n",
            "    if let Some(a) = b {\n        c(a);\n    }\n",
            "    return a(&B {\n        c,\n    });\n",
            "pub(crate) use a::{\n    b, c,\n};\n",
            "pub(crate) const fn a() -> B {\n    c\n}\n",
            "    let a = S { b: 1 }\n        .c('{', '\\'', \"}\\\";\");\n",
            "const T: &str = \"one;\ntwo }\nthree\";\n",
            "const T: &str = r#\"one\";\ntwo\"#;\n",
            "fn a<T>(\n    b: &'static str,\n) -> C\nwhere\n    T: D,\n{\n    e // }\n}\n",
            "    #[arg(\n        long,\n    )]\n    /// Words; more,\n    b: Option<C>,\n",
            "    {\n        a();\n    }\n",
            "    a(\n        /* ) */ b,\n    );\n",
            "    call(x);\n",
        ] {
            let code = format!("before;\n#[cfg(feature = \"full\")]\n{item}    None => after,\n");
            assert_eq!(strip(&code).unwrap().0, "before;\n    None => after,\n", "{item}");
        }
    }

    #[test]
    fn a_mark_that_nothing_replaced_is_found() {
        assert_eq!(mark_left("one\n@SIZES-LONG@\n").as_deref(), Some("@SIZES-LONG@"));
        for fine in ["", "uses: actions/checkout@3d3c # v7\nuses: a/b@c", "@one", "a@b.example and c@d.example", "\"$@\" and \"$@\""] {
            assert_eq!(mark_left(fine), None, "{fine}");
        }
    }

    #[test]
    fn tests_that_need_the_whole_eva_are_cut_too() {
        let code = "fn a() {}\n\n#[cfg(all(test, feature = \"full\"))]\nmod tests {\n    fn b() {}\n}\n";
        assert_eq!(strip(code).unwrap().0, "fn a() {}\n\n");
    }

    #[test]
    fn a_form_that_cannot_be_cut_is_an_error() {
        for code in ["#[cfg(all(unix, feature = \"full\"))]\nmod a;\n", "#[cfg(feature = \"full\")]\nmod a {\n", "    let a = cfg!(feature = \"full\");\n"] {
            assert!(strip(code).is_err(), "{code}");
        }
    }

    #[test]
    fn a_manifest_loses_the_feature_and_what_it_needs() {
        let manifest = "[package]\nname = \"eva-cli\"\n\n[features]\ndefault = [\"full\"]\nfull = [\"dep:web\", \"dep:zip\"]\n\n[[bin]]\nname = \"eva\"\n\n[[bin]]\nname = \"tray\"\nrequired-features = [\"full\"]\n\n[dependencies]\nweb = { path = \"../web\", optional = true }\nturns = { path = \"../turns\" }\n\n[target.'cfg(windows)'.dependencies]\nzip = { version = \"1\", optional = true }\n";
        let plain = without_full(manifest).unwrap();
        for word in ["full", "web", "tray", "zip", "features"] {
            assert!(!plain.contains(word), "{word}: {plain}");
        }
        assert!(plain.contains("turns = { path = \"../turns\" }") && plain.contains("name = \"eva\""));
        let left = without_full("[features]\ntesting = []\n").unwrap();
        assert_eq!(left, "[features]\ntesting = []\n");
    }

    #[test]
    fn the_crates_are_followed_through_tests_and_systems_but_not_through_what_is_optional() {
        let manifests = BTreeMap::from([
            ("eva-cli", "[dependencies]\na = { path = \"../a\" }\nb = { path = \"../b\", optional = true }\n[target.'cfg(windows)'.dependencies]\nw = { path = \"../w\" }\n"),
            ("a", "[dev-dependencies]\nt = { path = \"../t\" }\n"),
            ("t", ""),
            ("w", "[dependencies]\na = { path = \"../a\" }\n"),
        ]);
        let found = needed(&|name| manifests.get(name).map(|text| text.to_string()).ok_or(format!("no {name}"))).unwrap();
        assert_eq!(found.into_iter().collect::<Vec<_>>(), ["a", "eva-cli", "t", "w"]);
        assert!(needed(&|_| Ok("[dependencies]\na = { path = \"../../outside\" }\n".into())).is_err());
    }

    #[test]
    fn only_an_empty_folder_or_its_own_is_written_over() {
        let dir = tempfile::tempdir().unwrap();
        empty(dir.path()).unwrap();
        fs::write(dir.path().join("mine.txt"), "x").unwrap();
        assert!(empty(dir.path()).unwrap_err().contains("other files"));
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(MARK), "x").unwrap();
        empty(dir.path()).unwrap();
        let left: Vec<_> = fs::read_dir(dir.path()).unwrap().flatten().map(|entry| entry.file_name()).collect();
        assert_eq!(left, [".git"]);
    }

    /// The real workspace: what a stranger gets holds the agent, and nothing of the rest of Eva.
    #[test]
    fn this_workspace_gives_the_agent_alone() {
        let root = crate::workspace_root().unwrap();
        let mut tracked = Vec::new();
        for start in ["crates", "dist-notes"] {
            all_files(&root, &root.join(start), &mut tracked);
        }
        tracked.extend(["LICENSE", "CODE_OF_CONDUCT.md", "Cargo.lock"].map(String::from));
        let (files, crates) = collect(&root, &tracked, "someone/some-agent").unwrap();
        for name in ["eva-daemon", "eva-web", "eva-app", "eva-factory", "eva-control", "eva-machines", "wb", "xtask"] {
            assert!(!crates.contains(name), "{name}");
        }
        for name in ["eva-agent", "eva-harness", "eva-tui", "eva-turns", "eva-plugins"] {
            assert!(crates.contains(name), "{name}");
        }
        assert_eq!(files["LICENSE"], fs::read(root.join("LICENSE")).unwrap());
        for (path, content) in &files {
            let text = String::from_utf8_lossy(content);
            assert!(!text.contains("feature = \"full\"") && !text.contains(PLACE), "{path}");
        }
        // Every picture that the README shows is there, whole.
        let readme = String::from_utf8_lossy(&files["README.md"]);
        let shown: Vec<&str> = readme.split("src=\"").skip(1).filter_map(|rest| rest.split('"').next()).collect();
        assert!(!shown.is_empty() && shown.iter().all(|name| files.get(*name).is_some_and(|file| file.starts_with(b"\x89PNG"))), "{shown:?}");
        assert!(files.contains_key(".github/workflows/ci.yml") && files.contains_key(".gitleaks.toml") && files.contains_key("install.sh") && files.contains_key("install.ps1"));
        for (path, content) in files.iter().filter(|(path, _)| path.ends_with(".rs")) {
            let text = String::from_utf8_lossy(content);
            let folder = Path::new(path).parent().unwrap();
            for wanted in ["include_str!(\"", "include_bytes!(\""].iter().flat_map(|call| text.split(call).skip(1)).filter_map(|rest| rest.split('"').next()) {
                assert!(files.contains_key(&plain(&folder.join(wanted))), "{path} reads {wanted}, which is not in the new repository");
            }
        }
        assert_eq!(collect(&root, &tracked, "someone/some-agent").unwrap().0, files, "the same again");
    }

    /// The path without its `..`.
    fn plain(path: &Path) -> String {
        let mut parts: Vec<String> = Vec::new();
        for part in path.components() {
            match part {
                std::path::Component::ParentDir => drop(parts.pop()),
                other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
            }
        }
        parts.join("/")
    }

    /// The commands that `eva` has by the code of its `main.rs`.
    fn commands(main: &str) -> BTreeSet<String> {
        let (_, list) = main.split_once("\nenum Command {\n").expect("enum Command");
        let list = list.split("\n}\n").next().unwrap();
        let name = |line: &str| {
            let line = line.strip_prefix("    ").filter(|line| line.starts_with(|c: char| c.is_ascii_uppercase()))?;
            let word: String = line.chars().take_while(char::is_ascii_alphanumeric).collect();
            Some(word.char_indices().map(|(at, c)| if at > 0 && c.is_ascii_uppercase() { format!("-{c}") } else { c.to_string() }).collect::<String>().to_ascii_lowercase())
        };
        list.lines().filter_map(name).collect()
    }

    /// A person who has only the agent is never sent to a command that it does not have.
    #[test]
    fn no_text_of_the_agent_names_a_command_that_only_the_whole_eva_has() {
        // The agent runs four checks of eva-doctor (AGENT_DOCTOR_CHECKS). One of them names a command that
        // it does not have, and `only_of_the_agent` in main.rs writes another sentence there.
        // Its list of commands holds only those of a folder, so the names of other places never show.
        const NEVER_SHOWN: [&str; 4] =
            ["crates/eva-doctor/src/checks.rs", "crates/eva-doctor/src/voice.rs", "crates/eva-cli/src/chat/commands.rs", "crates/eva-kits/src/freehand.rs"];
        // It says to the owner of a whole Eva how to remove that one.
        const SAID_ON_PURPOSE: [&str; 2] = ["belongs to the whole Eva. eva setup remove takes it away.", "row.fix.contains(\"eva serve\")"];
        let root = crate::workspace_root().unwrap();
        let mut tracked = Vec::new();
        for start in ["crates", "dist-notes"] {
            all_files(&root, &root.join(start), &mut tracked);
        }
        tracked.extend(["LICENSE", "CODE_OF_CONDUCT.md", "Cargo.lock"].map(String::from));
        let (files, _) = collect(&root, &tracked, "someone/some-agent").unwrap();
        let whole = fs::read_to_string(root.join("crates/eva-cli/src/main.rs")).unwrap().replace("\r\n", "\n");
        let here = commands(&String::from_utf8_lossy(&files["crates/eva-cli/src/main.rs"]));
        let missing: BTreeSet<String> = commands(&whole).difference(&here).cloned().collect();
        assert!(missing.contains("setup") && missing.contains("other-eva") && here.contains("run"), "{missing:?}");
        let mut wrong = Vec::new();
        for (path, content) in &files {
            let code = path.ends_with(".rs");
            if NEVER_SHOWN.contains(&path.as_str()) || code && (!path.contains("/src/") || path.ends_with("tests.rs")) || path == "Cargo.lock" {
                continue;
            }
            let text = String::from_utf8_lossy(content);
            let shown = if code { text.split("#[cfg(test)]\nmod ").next().unwrap() } else { &text };
            let helps = ["derive(Args", "derive(Subcommand", "Parser)]"].iter().any(|derived| shown.contains(derived));
            for line in shown.lines() {
                // A comment is for who reads the code, except where `clap` makes the help of it.
                let comment = line.trim_start().starts_with("//") && !(helps && line.trim_start().starts_with("///"));
                if code && comment || SAID_ON_PURPOSE.iter().any(|said| line.contains(said)) {
                    continue;
                }
                let named = line.split("eva ").skip(1).map(|rest| rest.chars().take_while(|c| c.is_ascii_lowercase() || *c == '-').collect::<String>());
                let quoted = |word: &str| [format!("`eva {word}"), format!("\"eva {word}"), format!(": eva {word}"), format!("run eva {word}")].iter().any(|there| line.contains(there.as_str()));
                wrong.extend(named.filter(|word| missing.contains(word) && quoted(word)).map(|word| format!("{path}: eva {word}: {}", line.trim())));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    fn all_files(root: &Path, folder: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                all_files(root, &path, found);
            } else {
                found.push(path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

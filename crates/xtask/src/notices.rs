//! `THIRD-PARTY-NOTICES.txt`: the licences of the third-party crates built into the shipped programs.
//!
//! `cargo tree` names the packages the four shipped binaries are built from for one target, through
//! normal dependencies and with the features the build really turns on. `cargo metadata` gives each
//! package's licence and source folder. Both come with cargo, so no extra tool is needed. The text
//! is deterministic and never contains a local path.
//!
//! The dependency graph in `cargo metadata` is not used for the list: it also holds optional
//! dependencies that the build never turns on, for example one named only in a `dep?/feature`
//! entry, or one turned on by a feature that only another platform uses.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::runner::{CommandRunner, CommandSpec, MAC_EXTRA_BINS, SHIPPED_BINS};

/// File name of the notices file at the top of every bundle.
pub const NOTICES_FILENAME: &str = "THIRD-PARTY-NOTICES.txt";

/// Licence identifiers a third-party package may use (SPDX, compared without regard to case).
/// For `A OR B` one allowed side is enough; for `A AND B` both sides must be allowed.
pub const ALLOWED_LICENCES: &[&str] = &[
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    "MIT-0",
    "MPL-2.0",
    "OpenSSL",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "Zlib",
];

/// Start of the top-level file names that count as licence texts (compared without regard to case).
const LICENCE_FILE_PREFIXES: [&str; 6] = [
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "UNLICENSE",
    "COPYRIGHT",
];

const RULE_HEAVY: &str = "========================================================================";
const RULE_LIGHT: &str = "------------------------------------------------------------------------";

/// One third-party package built into the shipped programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThirdPartyPackage {
    pub name: String,
    pub version: String,
    pub license: Option<String>,
    pub license_file: Option<String>,
    pub repository: Option<String>,
    pub authors: Vec<String>,
    /// Folder holding the package's `Cargo.toml`. Read from, never printed.
    pub source_dir: PathBuf,
}

impl ThirdPartyPackage {
    fn label(&self) -> String {
        format!("{} {}", self.name, self.version)
    }
}

/// `rustc -vV`, whose `host:` line names the target the release build uses (it passes no `--target`).
pub fn rustc_version_command(workspace_root: &Path) -> CommandSpec {
    CommandSpec {
        program: "rustc".to_string(),
        args: vec!["-vV".to_string()],
        cwd: workspace_root.to_path_buf(),
        env: Vec::new(),
    }
}

/// `cargo metadata` for the workspace, with only the packages used on `target_triple`.
pub fn cargo_metadata_command(workspace_root: &Path, target_triple: &str) -> CommandSpec {
    CommandSpec {
        program: "cargo".to_string(),
        args: vec![
            "metadata".to_string(),
            "--format-version".to_string(),
            "1".to_string(),
            "--locked".to_string(),
            "--filter-platform".to_string(),
            target_triple.to_string(),
        ],
        cwd: workspace_root.to_path_buf(),
        env: Vec::new(),
    }
}

/// `cargo tree` for the workspace packages in `packages`: one `name vX.Y.Z ...` line for every
/// package built into them on `target_triple` through normal dependencies (not dev or build
/// dependencies). Like `cargo build`, it turns on the features of all the packages together.
pub fn cargo_tree_command(
    workspace_root: &Path,
    target_triple: &str,
    packages: &[String],
) -> CommandSpec {
    let mut args: Vec<String> = [
        "tree",
        "--locked",
        "--target",
        target_triple,
        "--edges",
        "normal",
        "--prefix",
        "none",
        "--format",
        "{p}",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    for pkg in packages {
        args.push("--package".to_string());
        args.push(pkg.clone());
    }
    CommandSpec {
        program: "cargo".to_string(),
        args,
        cwd: workspace_root.to_path_buf(),
        env: Vec::new(),
    }
}

/// Ask `rustc -vV` for the host target triple.
pub fn host_target_triple(
    runner: &dyn CommandRunner,
    workspace_root: &Path,
) -> Result<String, String> {
    let out = runner.run(&rustc_version_command(workspace_root))?;
    if !out.success() {
        return Err(format!(
            "`rustc -vV` failed (exit {}): {}",
            out.status_code,
            out.stderr.trim()
        ));
    }
    out.stdout
        .lines()
        .find_map(|line| line.strip_prefix("host:"))
        .map(|triple| triple.trim().to_string())
        .filter(|triple| !triple.is_empty())
        .ok_or_else(|| "`rustc -vV` did not report a host target.".to_string())
}

/// Build the notices text for the host target: run `rustc -vV`, `cargo metadata` and `cargo tree`,
/// check the licence policy, and read the licence files.
pub fn generate_notices(
    runner: &dyn CommandRunner,
    workspace_root: &Path,
) -> Result<String, String> {
    let triple = host_target_triple(runner, workspace_root)?;
    let metadata = runner.run(&cargo_metadata_command(workspace_root, &triple))?;
    if !metadata.success() {
        return Err(format!(
            "`cargo metadata` failed (exit {}): {}",
            metadata.status_code,
            metadata.stderr.trim()
        ));
    }
    let mut shipped = shipped_packages(&metadata.stdout)?;
    if triple.contains("apple") {
        let meta = parse_metadata(&metadata.stdout)?;
        let (packages, members) = packages_and_members(&meta)?;
        shipped.extend(package_names(packages, &members, &MAC_EXTRA_BINS)?);
    }
    let tree = runner.run(&cargo_tree_command(workspace_root, &triple, &shipped))?;
    if !tree.success() {
        return Err(format!(
            "`cargo tree` failed (exit {}): {}",
            tree.status_code,
            tree.stderr.trim()
        ));
    }
    notices_from_cargo(&metadata.stdout, &tree.stdout, &triple)
}

/// Build the notices text for `target_triple` from `cargo metadata` JSON and the `cargo tree`
/// output of [`cargo_tree_command`].
pub fn notices_from_cargo(
    metadata_json: &str,
    tree_output: &str,
    target_triple: &str,
) -> Result<String, String> {
    notices_of(&SHIPPED_BINS, metadata_json, tree_output, target_triple)
}

/// The same for these programs only.
pub fn notices_of(bins: &[&str], metadata_json: &str, tree_output: &str, target_triple: &str) -> Result<String, String> {
    let packages = packages_of(bins, metadata_json, tree_output)?;
    check_licence_policy(&packages)?;
    render_notices(&packages, target_triple)
}

fn str_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(one_line)
        .filter(|s| !s.is_empty())
}

/// Collapse any run of whitespace (line breaks included) into one space.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The package list and the workspace member ids of `cargo metadata` output.
fn packages_and_members(meta: &Value) -> Result<(&[Value], BTreeSet<&str>), String> {
    let packages = meta
        .get("packages")
        .and_then(Value::as_array)
        .ok_or_else(|| "`cargo metadata` output has no package list.".to_string())?;
    let members = meta
        .get("workspace_members")
        .and_then(Value::as_array)
        .ok_or_else(|| "`cargo metadata` output has no workspace member list.".to_string())?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    Ok((packages, members))
}

fn parse_metadata(metadata_json: &str) -> Result<Value, String> {
    serde_json::from_str(metadata_json)
        .map_err(|e| format!("could not read `cargo metadata` output: {e}"))
}

fn is_member(package: &Value, members: &BTreeSet<&str>) -> bool {
    package
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(|id| members.contains(id))
}

/// Names of the workspace packages that build these programs, each once.
fn package_names(
    packages: &[Value],
    members: &BTreeSet<&str>,
    bins: &[&str],
) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = Vec::new();
    for bin in bins {
        let name = packages
            .iter()
            .find(|p| is_member(p, members) && builds_bin(p, bin))
            .and_then(|p| str_field(p, "name"))
            .ok_or_else(|| {
                format!("No workspace package in `cargo metadata` builds the program `{bin}`.")
            })?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

/// Names of the workspace packages that build the shipped binaries, read from `cargo metadata`
/// JSON. These are the packages [`cargo_tree_command`] asks about.
pub fn shipped_packages(metadata_json: &str) -> Result<Vec<String>, String> {
    let meta = parse_metadata(metadata_json)?;
    let (packages, members) = packages_and_members(&meta)?;
    package_names(packages, &members, &SHIPPED_BINS)
}

/// The `(name, version)` of every package in the output of [`cargo_tree_command`]. Each line starts
/// with `name vX.Y.Z`; what follows it (a source, `(proc-macro)`, or `(*)` for a package already
/// shown) is not needed.
fn tree_packages(tree_output: &str) -> Result<BTreeSet<(String, String)>, String> {
    let mut found = BTreeSet::new();
    for line in tree_output.lines() {
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else {
            continue;
        };
        let version = words
            .next()
            .and_then(|word| word.strip_prefix('v'))
            .filter(|version| !version.is_empty())
            .ok_or_else(|| format!("could not read the `cargo tree` line `{}`.", line.trim()))?;
        found.insert((name.to_string(), version.to_string()));
    }
    Ok(found)
}

/// Every package in the `cargo tree` output that is not a workspace member, with its licence and
/// source folder from `cargo metadata`, sorted by name then version.
pub fn third_party_packages(
    metadata_json: &str,
    tree_output: &str,
) -> Result<Vec<ThirdPartyPackage>, String> {
    packages_of(&SHIPPED_BINS, metadata_json, tree_output)
}

fn packages_of(bins: &[&str], metadata_json: &str, tree_output: &str) -> Result<Vec<ThirdPartyPackage>, String> {
    let meta = parse_metadata(metadata_json)?;
    let (packages, members) = packages_and_members(&meta)?;
    let built = tree_packages(tree_output)?;
    for shipped in package_names(packages, &members, bins)? {
        if !built.iter().any(|(name, _)| *name == shipped) {
            return Err(format!(
                "`cargo tree` does not list the workspace package `{shipped}`."
            ));
        }
    }

    let mut result = Vec::new();
    for (name, version) in built {
        let same: Vec<&Value> = packages
            .iter()
            .filter(|p| {
                p.get("name").and_then(Value::as_str) == Some(name.as_str())
                    && p.get("version").and_then(Value::as_str) == Some(version.as_str())
            })
            .collect();
        let pkg = match same.as_slice() {
            [pkg] => *pkg,
            [] => {
                return Err(format!(
                    "`cargo tree` lists `{name} {version}`, but `cargo metadata` does not describe it."
                ));
            }
            _ => {
                return Err(format!(
                    "`cargo metadata` describes more than one package `{name} {version}`, so the notices cannot tell which one is built."
                ));
            }
        };
        if is_member(pkg, &members) {
            continue;
        }
        let manifest_path = pkg
            .get("manifest_path")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                format!("`cargo metadata` gives no source folder for `{name} {version}`.")
            })?;
        let source_dir = Path::new(manifest_path)
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| {
                format!("`cargo metadata` gives no source folder for `{name} {version}`.")
            })?;
        let authors = pkg
            .get("authors")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(Value::as_str)
                    .map(one_line)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        result.push(ThirdPartyPackage {
            name,
            version,
            license: str_field(pkg, "license"),
            license_file: pkg
                .get("license_file")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty()),
            repository: str_field(pkg, "repository"),
            authors,
            source_dir,
        });
    }
    result.sort_by(compare_packages);
    Ok(result)
}

/// True when the package has a `bin` target called `bin`.
fn builds_bin(package: &Value, bin: &str) -> bool {
    let targets = package.get("targets").and_then(Value::as_array);
    targets.into_iter().flatten().any(|t| {
        let is_bin = t
            .get("kind")
            .and_then(Value::as_array)
            .is_some_and(|kinds| kinds.iter().any(|k| k.as_str() == Some("bin")));
        is_bin && t.get("name").and_then(Value::as_str) == Some(bin)
    })
}

fn compare_packages(a: &ThirdPartyPackage, b: &ThirdPartyPackage) -> Ordering {
    a.name
        .cmp(&b.name)
        .then_with(|| compare_versions(&a.version, &b.version))
}

/// Order versions numerically (`0.9.0` before `0.10.0`), a pre-release before its release.
fn compare_versions(a: &str, b: &str) -> Ordering {
    fn split(v: &str) -> (Vec<u64>, Option<&str>) {
        let without_build = v.split('+').next().unwrap_or(v);
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (without_build, None),
        };
        let numbers = core
            .split('.')
            .map(|part| part.parse::<u64>().unwrap_or(0))
            .collect();
        (numbers, pre)
    }
    let (a_core, a_pre) = split(a);
    let (b_core, b_pre) = split(b);
    a_core
        .cmp(&b_core)
        .then_with(|| match (a_pre, b_pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(x), Some(y)) => x.cmp(y),
        })
        .then_with(|| a.cmp(b))
}

/// Refuse packages with no licence information, or whose licence expression needs an identifier
/// outside [`ALLOWED_LICENCES`].
pub fn check_licence_policy(packages: &[ThirdPartyPackage]) -> Result<(), String> {
    for pkg in packages {
        match (&pkg.license, &pkg.license_file) {
            (None, None) => {
                return Err(format!(
                    "Third-party package `{}` gives no licence information, so it cannot be shipped.",
                    pkg.label()
                ));
            }
            (Some(expr), _) => {
                let disallowed = disallowed_licences(expr).map_err(|e| {
                    format!(
                        "Third-party package `{}` has a licence expression that could not be read (`{expr}`): {e}",
                        pkg.label()
                    )
                })?;
                if !disallowed.is_empty() {
                    return Err(format!(
                        "Third-party package `{}` uses the licence `{expr}`, and {} is not on the allowed list in crates/xtask/src/notices.rs.",
                        pkg.label(),
                        disallowed.join(", ")
                    ));
                }
            }
            (None, Some(_)) => {}
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    And,
    Or,
    With,
    Id(String),
}

fn tokenize(expr: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, tokens: &mut Vec<Token>| {
        if word.is_empty() {
            return;
        }
        let token = match word.to_ascii_uppercase().as_str() {
            "AND" => Token::And,
            "OR" => Token::Or,
            "WITH" => Token::With,
            _ => Token::Id(word.clone()),
        };
        tokens.push(token);
        word.clear();
    };
    for ch in expr.chars() {
        match ch {
            '(' | ')' | '/' => {
                flush(&mut word, &mut tokens);
                tokens.push(match ch {
                    '(' => Token::Open,
                    ')' => Token::Close,
                    // Older crates write `MIT/Apache-2.0` for `MIT OR Apache-2.0`.
                    _ => Token::Or,
                });
            }
            c if c.is_whitespace() => flush(&mut word, &mut tokens),
            c => word.push(c),
        }
    }
    flush(&mut word, &mut tokens);
    tokens
}

/// Result of checking part of an expression: empty when allowed, else the identifiers in the way.
struct Verdict {
    allowed: bool,
    blocking: BTreeSet<String>,
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.pos).cloned();
        self.pos += 1;
        token
    }

    fn or_expr(&mut self) -> Result<Verdict, String> {
        let mut verdict = self.and_expr()?;
        while self.peek() == Some(&Token::Or) {
            self.pos += 1;
            let right = self.and_expr()?;
            if verdict.allowed || right.allowed {
                verdict = Verdict {
                    allowed: true,
                    blocking: BTreeSet::new(),
                };
            } else {
                verdict.blocking.extend(right.blocking);
            }
        }
        Ok(verdict)
    }

    fn and_expr(&mut self) -> Result<Verdict, String> {
        let mut verdict = self.atom()?;
        while self.peek() == Some(&Token::And) {
            self.pos += 1;
            let right = self.atom()?;
            verdict.allowed = verdict.allowed && right.allowed;
            verdict.blocking.extend(right.blocking);
        }
        Ok(verdict)
    }

    fn atom(&mut self) -> Result<Verdict, String> {
        match self.next() {
            Some(Token::Open) => {
                let inner = self.or_expr()?;
                match self.next() {
                    Some(Token::Close) => Ok(inner),
                    _ => Err("a bracket is not closed".to_string()),
                }
            }
            Some(Token::Id(id)) => {
                let full = if self.peek() == Some(&Token::With) {
                    self.pos += 1;
                    match self.next() {
                        Some(Token::Id(exception)) => format!("{id} WITH {exception}"),
                        _ => return Err("`WITH` is not followed by an exception name".to_string()),
                    }
                } else {
                    id
                };
                let allowed = ALLOWED_LICENCES
                    .iter()
                    .any(|ok| ok.eq_ignore_ascii_case(&full));
                let mut blocking = BTreeSet::new();
                if !allowed {
                    blocking.insert(full);
                }
                Ok(Verdict { allowed, blocking })
            }
            Some(other) => Err(format!("unexpected {other:?}")),
            None => Err("the expression ends too early".to_string()),
        }
    }
}

/// Check an SPDX licence expression against [`ALLOWED_LICENCES`].
///
/// Returns the identifiers that keep it from being allowed (empty when it is allowed), or an error
/// when the expression cannot be read.
pub fn disallowed_licences(expr: &str) -> Result<Vec<String>, String> {
    let tokens = tokenize(expr);
    if tokens.is_empty() {
        return Err("the expression is empty".to_string());
    }
    let mut parser = Parser { tokens, pos: 0 };
    let verdict = parser.or_expr()?;
    if parser.pos != parser.tokens.len() {
        return Err("there is text after the end of the expression".to_string());
    }
    if verdict.allowed {
        Ok(Vec::new())
    } else {
        Ok(verdict.blocking.into_iter().collect())
    }
}

fn is_licence_file_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    LICENCE_FILE_PREFIXES
        .iter()
        .any(|prefix| upper.starts_with(prefix))
}

/// Normalise a licence text for printing and grouping: LF line endings, no byte-order mark, no
/// trailing whitespace at the end.
pub fn normalise_licence_text(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.trim_end().to_string()
}

/// Name to print for a `license-file` value: its relative path with `/`, or only its file name when
/// the value is absolute or climbs out of the package folder.
fn display_licence_file(value: &str) -> String {
    let path = Path::new(value);
    let plain = path
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if plain {
        let parts: Vec<String> = path
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        if !parts.is_empty() {
            return parts.join("/");
        }
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "licence file".to_string())
}

/// Read a package's licence files: `(printed name, normalised text)`, sorted by name.
fn read_licence_files(pkg: &ThirdPartyPackage) -> Result<Vec<(String, String)>, String> {
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    let mut read_paths: Vec<PathBuf> = Vec::new();

    let listing = fs::read_dir(&pkg.source_dir).map_err(|e| {
        format!(
            "Could not read the source folder of third-party package `{}`: {e}",
            pkg.label()
        )
    })?;
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for item in listing {
        let item = item.map_err(|e| {
            format!(
                "Could not read the source folder of third-party package `{}`: {e}",
                pkg.label()
            )
        })?;
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        if is_licence_file_name(&name) && path.is_file() {
            candidates.push((name, path));
        }
    }

    // The font embedded in charts and PDFs has a separate notice inside
    // the package. The root licences cover the Rust wrapper.
    if pkg.name == "damascene-fonts-roboto" {
        let name = "fonts/LICENSE-Roboto.txt";
        candidates.push((name.to_string(), pkg.source_dir.join(name)));
    }

    if let Some(value) = &pkg.license_file {
        let direct = pkg.source_dir.join(value);
        let path = if direct.is_file() {
            Some(direct)
        } else {
            // `cargo package` copies a licence file from outside the package into its root.
            Path::new(value)
                .file_name()
                .map(|n| pkg.source_dir.join(n))
                .filter(|p| p.is_file())
        };
        if let Some(path) = path {
            candidates.push((display_licence_file(value), path));
        }
    }

    for (name, path) in candidates {
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if read_paths.contains(&canonical) || found.contains_key(&name) {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| {
            format!(
                "Could not read licence file `{name}` of third-party package `{}`: {e}",
                pkg.label()
            )
        })?;
        read_paths.push(canonical);
        found.insert(name, normalise_licence_text(&bytes));
    }
    Ok(found.into_iter().collect())
}

/// Render the notices text for `packages` (already sorted and checked).
pub fn render_notices(
    packages: &[ThirdPartyPackage],
    target_triple: &str,
) -> Result<String, String> {
    // Distinct text -> the `name version (file)` lines it applies to.
    let mut texts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut without_files: Vec<&ThirdPartyPackage> = Vec::new();
    for pkg in packages {
        let files = read_licence_files(pkg)?;
        let mut any = false;
        for (file, text) in files {
            if text.is_empty() {
                continue;
            }
            any = true;
            texts
                .entry(text)
                .or_default()
                .push(format!("{} ({file})", pkg.label()));
        }
        if !any {
            without_files.push(pkg);
        }
    }
    // Print each text once, in the order of the first package it applies to.
    let mut groups: Vec<(Vec<String>, String)> = texts
        .into_iter()
        .map(|(text, users)| (users, text))
        .collect();
    groups.sort_by(|a, b| a.0.first().cmp(&b.0.first()).then_with(|| a.1.cmp(&b.1)));

    let mut out = String::new();
    out.push_str("Third-party notices for Eva\n");
    out.push_str(RULE_HEAVY);
    out.push_str("\n\n");
    out.push_str(
        "This file lists the third-party Rust packages that are built into the\n\
         programs in this bundle, with their licences.\n\
         Eva itself is under the licence in the LICENSE file. That licence does not\n\
         cover the packages below: each one keeps its own licence.\n\n",
    );
    out.push_str(&format!(
        "This list was made from Cargo.lock for the target {}.\n",
        one_line(target_triple)
    ));
    out.push_str(&format!(
        "It names {} packages and gives {} distinct licence texts.\n\n",
        packages.len(),
        groups.len()
    ));

    out.push_str(&format!("Packages ({})\n", packages.len()));
    out.push_str(RULE_LIGHT);
    out.push_str("\n\n");
    for pkg in packages {
        out.push_str(&pkg.label());
        out.push('\n');
        let licence = pkg
            .license
            .clone()
            .unwrap_or_else(|| "see licence file".to_string());
        out.push_str(&format!("  Licence: {licence}\n"));
        if let Some(repo) = &pkg.repository {
            out.push_str(&format!("  Repository: {repo}\n"));
        }
        out.push('\n');
    }

    if !without_files.is_empty() {
        out.push_str(&format!(
            "Packages that ship no licence file ({})\n",
            without_files.len()
        ));
        out.push_str(RULE_LIGHT);
        out.push_str("\n\n");
        out.push_str(
            "These packages name their licence in Cargo.toml but include no licence\n\
             file in their source, so no text is printed for them below.\n\n",
        );
        for pkg in &without_files {
            out.push_str(&pkg.label());
            out.push('\n');
            let licence = pkg
                .license
                .clone()
                .unwrap_or_else(|| "see licence file".to_string());
            out.push_str(&format!("  Licence: {licence}\n"));
            let authors = if pkg.authors.is_empty() {
                "none listed".to_string()
            } else {
                pkg.authors.join(", ")
            };
            out.push_str(&format!("  Authors: {authors}\n\n"));
        }
    }

    out.push_str(&format!("Licence texts ({})\n", groups.len()));
    out.push_str(RULE_LIGHT);
    out.push('\n');
    for (users, text) in &groups {
        out.push('\n');
        out.push_str(RULE_HEAVY);
        out.push_str("\nApplies to:\n");
        for user in users {
            out.push_str("  ");
            out.push_str(user);
            out.push('\n');
        }
        out.push_str(RULE_LIGHT);
        out.push_str("\n\n");
        out.push_str(text);
        out.push('\n');
    }
    out.push_str("\nHermes Agent · running tool result excerpts in eva-context\n");
    out.push_str("https://github.com/NousResearch/hermes-agent/blob/89d051cef4283d8006fb52186e751282c05f9d42/agent/context_compressor_prune.py\n\n");
    // Git may check the embedded notice out with CRLF on Windows.
    let hermes = include_bytes!("../../eva-context/NOTICE.hermes");
    out.push_str(&normalise_licence_text(hermes));
    out.push('\n');
    Ok(out)
}

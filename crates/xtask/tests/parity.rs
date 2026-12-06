#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use xtask::workspace_root;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Verdict {
    Kept,
    KeptUnproven,
    BringBack,
    Moved,
    Dropped,
}

impl Verdict {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "kept" => Some(Self::Kept),
            "kept, unproven" => Some(Self::KeptUnproven),
            "bring back" => Some(Self::BringBack),
            "moved" => Some(Self::Moved),
            "dropped" => Some(Self::Dropped),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Kept => "kept",
            Self::KeptUnproven => "kept, unproven",
            Self::BringBack => "bring back",
            Self::Moved => "moved",
            Self::Dropped => "dropped",
        }
    }
}

#[derive(Debug, Clone)]
struct ParityRow {
    line: usize,
    section: String,
    ability: String,
    verdict_raw: String,
    notes: String,
}

#[derive(Debug, Default)]
struct TestIndex {
    /// Normalized crate name (hyphens turned into underscores) -> set of test function names.
    by_crate: BTreeMap<String, BTreeSet<String>>,
    /// All test function names across the workspace.
    all_names: BTreeSet<String>,
}

impl TestIndex {
    fn insert(&mut self, crate_name: &str, fn_name: &str) {
        let norm = normalize_crate_name(crate_name);
        self.by_crate
            .entry(norm)
            .or_default()
            .insert(fn_name.to_string());
        self.all_names.insert(fn_name.to_string());
    }

    fn contains(&self, spec: &str) -> bool {
        if let Some((crate_part, fn_part)) = spec.split_once("::") {
            let norm = normalize_crate_name(crate_part);
            let fn_name = fn_part.rsplit("::").next().unwrap_or(fn_part);
            self.by_crate
                .get(&norm)
                .is_some_and(|set| set.contains(fn_name))
        } else {
            self.all_names.contains(spec)
        }
    }
}

fn normalize_crate_name(name: &str) -> String {
    name.trim().replace('-', "_")
}

fn collect_workspace_tests(crates_dir: &Path) -> Result<TestIndex, String> {
    let mut index = TestIndex::default();
    let entries = fs::read_dir(crates_dir)
        .map_err(|e| format!("failed to read {}: {e}", crates_dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read dir entry: {e}"))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(crate_name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        walk_rust_files(&path, crate_name, &mut index)?;
    }
    Ok(index)
}

fn walk_rust_files(dir: &Path, crate_name: &str, index: &mut TestIndex) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("failed to read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to read entry in {}: {e}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().and_then(|s| s.to_str()) == Some("target") {
                continue;
            }
            walk_rust_files(&path, crate_name, index)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            let src = fs::read_to_string(&path)
                .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
            for name in extract_test_functions(&src) {
                index.insert(crate_name, &name);
            }
        }
    }
    Ok(())
}

/// Extract function names decorated with `#[test]` or `#[*::test...]` (e.g. `#[tokio::test]`).
fn extract_test_functions(src: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending_test = false;
    for raw_line in src.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if is_test_attribute(line) {
            pending_test = true;
            continue;
        }
        if pending_test {
            if line.starts_with("#[") {
                continue;
            }
            if let Some(name) = parse_fn_name(line) {
                found.push(name);
            }
            pending_test = false;
        }
    }
    found
}

fn is_test_attribute(line: &str) -> bool {
    let Some(rest) = line.strip_prefix("#[") else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(']') else {
        return false;
    };
    let head = inner.split('(').next().unwrap_or(inner).trim();
    head == "test" || head.ends_with("::test")
}

fn parse_fn_name(line: &str) -> Option<String> {
    let mut rest = line.trim_start();
    if let Some(after_pub) = rest.strip_prefix("pub") {
        let after_pub = after_pub.trim_start();
        if let Some(in_parens) = after_pub.strip_prefix('(') {
            let (_, tail) = in_parens.split_once(')')?;
            rest = tail.trim_start();
        } else if after_pub.len() < rest.len() - 3 {
            rest = after_pub;
        }
    }
    if let Some(after_async) = rest.strip_prefix("async") {
        if after_async.starts_with(char::is_whitespace) {
            rest = after_async.trim_start();
        }
    }
    let after_fn = rest.strip_prefix("fn")?;
    if !after_fn.starts_with(char::is_whitespace) {
        return None;
    }
    let name: String = after_fn
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn parse_parity_tables(markdown: &str) -> Result<Vec<ParityRow>, String> {
    let mut rows = Vec::new();
    let mut current_section = String::new();
    let mut in_table = false;
    let mut saw_separator = false;

    for (idx, raw_line) in markdown.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if let Some(heading) = line.strip_prefix("## ") {
            current_section = heading.trim().to_string();
            in_table = false;
            saw_separator = false;
            continue;
        }
        if !line.starts_with('|') {
            in_table = false;
            saw_separator = false;
            continue;
        }
        let cells = split_markdown_row(line);
        if !in_table {
            if cells.len() != 3 {
                return Err(format!(
                    "line {line_no}: expected 3 table columns, found {}",
                    cells.len()
                ));
            }
            in_table = true;
            saw_separator = false;
            continue;
        }
        if !saw_separator {
            if is_separator_row(&cells) {
                saw_separator = true;
                continue;
            }
            return Err(format!("line {line_no}: expected markdown table separator row"));
        }
        if cells.len() != 3 {
            return Err(format!(
                "line {line_no}: expected 3 table columns, found {}",
                cells.len()
            ));
        }
        rows.push(ParityRow {
            line: line_no,
            section: current_section.clone(),
            ability: cells[0].clone(),
            verdict_raw: cells[1].clone(),
            notes: cells[2].clone(),
        });
    }

    if rows.is_empty() {
        return Err("no parity table rows found".to_string());
    }
    Ok(rows)
}

fn split_markdown_row(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner.split('|').map(|cell| cell.trim().to_string()).collect()
}

fn is_separator_row(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|c| {
            let s = c.trim();
            !s.is_empty() && s.chars().all(|ch| ch == '-' || ch == ':' || ch == ' ') && s.contains('-')
        })
}

fn parse_test_names(notes: &str) -> Vec<String> {
    notes
        .split(',')
        .map(|part| part.trim().trim_matches('`').trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn validate_parity(
    markdown: &str,
    tests: &TestIndex,
) -> Result<(BTreeMap<Verdict, usize>, Vec<ParityRow>), Vec<String>> {
    let rows = match parse_parity_tables(markdown) {
        Ok(r) => r,
        Err(e) => return Err(vec![e]),
    };

    let mut counts: BTreeMap<Verdict, usize> = BTreeMap::new();
    for v in [
        Verdict::Kept,
        Verdict::KeptUnproven,
        Verdict::BringBack,
        Verdict::Moved,
        Verdict::Dropped,
    ] {
        counts.insert(v, 0);
    }

    let mut errors = Vec::new();
    let mut unproven = Vec::new();

    for row in rows {
        if row.ability.is_empty() {
            errors.push(format!("line {}: empty ability name", row.line));
            continue;
        }
        let Some(verdict) = Verdict::parse(&row.verdict_raw) else {
            errors.push(format!(
                "line {} ({}): missing or unknown verdict `{}`",
                row.line, row.ability, row.verdict_raw
            ));
            continue;
        };
        *counts.entry(verdict).or_insert(0) += 1;

        match verdict {
            Verdict::Kept => {
                let names = parse_test_names(&row.notes);
                if names.is_empty() {
                    errors.push(format!(
                        "line {} ({}): verdict is `kept` but no test name is listed",
                        row.line, row.ability
                    ));
                    continue;
                }
                for name in names {
                    if !tests.contains(&name) {
                        errors.push(format!(
                            "line {} ({}): listed test `{name}` was not found as a #[test] function under crates/",
                            row.line, row.ability
                        ));
                    }
                }
            }
            Verdict::KeptUnproven => {
                unproven.push(row);
            }
            Verdict::BringBack | Verdict::Moved | Verdict::Dropped => {
                if row.notes.trim().is_empty() {
                    errors.push(format!(
                        "line {} ({}): verdict `{}` needs a short explanation",
                        row.line,
                        row.ability,
                        verdict.as_str()
                    ));
                }
            }
        }
    }

    if errors.is_empty() {
        Ok((counts, unproven))
    } else {
        Err(errors)
    }
}

#[test]
fn parity_doc_matches_workspace_tests() {
    let root = workspace_root().expect("workspace root");
    let doc_path = root.join("docs/parity.md");
    let markdown = fs::read_to_string(&doc_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", doc_path.display()));
    let tests = collect_workspace_tests(&root.join("crates"))
        .unwrap_or_else(|e| panic!("failed to index workspace tests: {e}"));

    let (counts, unproven) = match validate_parity(&markdown, &tests) {
        Ok(res) => res,
        Err(errors) => {
            panic!(
                "docs/parity.md failed validation ({} error(s)):\n- {}",
                errors.len(),
                errors.join("\n- ")
            );
        }
    };

    println!("parity verdict counts:");
    for (verdict, count) in &counts {
        println!("  {}: {}", verdict.as_str(), count);
    }
    if !unproven.is_empty() {
        println!("kept, unproven ({}):", unproven.len());
        for row in &unproven {
            println!("  [{}] {}", row.section, row.ability);
        }
    }
}

#[test]
fn validator_rejects_missing_or_unknown_verdicts() {
    let mut index = TestIndex::default();
    index.insert("eva-daemon", "some_test");

    let md = "\
## Source

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| Missing verdict |  | notes |
| Unknown verdict | maybe | notes |
";
    let errs = validate_parity(md, &index).unwrap_err();
    assert_eq!(errs.len(), 2, "expected 2 errors, got: {errs:?}");
    assert!(errs[0].contains("missing or unknown verdict"));
    assert!(errs[1].contains("missing or unknown verdict"));
}

#[test]
fn validator_rejects_kept_without_tests_or_missing_test_fn() {
    let mut index = TestIndex::default();
    index.insert("eva-daemon", "real_test");

    let md = "\
## Source

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| No test named | kept |  |
| Missing fn | kept | `eva-daemon::no_such_test` |
| Wrong crate | kept | `wb::real_test` |
| Bare name ok | kept | `real_test` |
| Qualified ok | kept | `eva-daemon::real_test` |
| Unproven allowed | kept, unproven | Not yet covered by a test. |
";
    let errs = validate_parity(md, &index).unwrap_err();
    assert_eq!(errs.len(), 3, "expected 3 errors, got: {errs:?}");
    assert!(errs[0].contains("no test name is listed"));
    assert!(errs[1].contains("eva-daemon::no_such_test"));
    assert!(errs[2].contains("wb::real_test"));
}

#[test]
fn validator_counts_verdicts_including_kept_unproven() {
    let mut index = TestIndex::default();
    index.insert("eva-daemon", "real_test");

    let md = "\
## Source

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| A | kept | `eva-daemon::real_test` |
| B | kept, unproven | Missing end-to-end test. |
| C | bring back | Not implemented yet. |
| D | moved | Moved to factory jobs. |
| E | dropped | Replaced by simpler flow. |
";
    let (counts, unproven) = validate_parity(md, &index).expect("valid parity table");
    assert_eq!(counts[&Verdict::Kept], 1);
    assert_eq!(counts[&Verdict::KeptUnproven], 1);
    assert_eq!(counts[&Verdict::BringBack], 1);
    assert_eq!(counts[&Verdict::Moved], 1);
    assert_eq!(counts[&Verdict::Dropped], 1);
    assert_eq!(unproven.len(), 1);
    assert_eq!(unproven[0].ability, "B");
}

#[test]
fn extract_test_functions_handles_sync_async_and_extra_attributes() {
    let src = r#"
#[test]
fn plain_test() {}

#[tokio::test]
#[ignore]
async fn async_ignored_test() {}

#[cfg(unix)]
#[test]
pub fn pub_unix_test() {}

fn helper_not_a_test() {}
"#;
    let found = extract_test_functions(src);
    assert_eq!(
        found,
        vec!["plain_test", "async_ignored_test", "pub_unix_test"]
    );
}

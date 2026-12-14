//! Auto-import an existing code factory or Git repository folder into Eva's `FactoryStore`.

use std::fs;
use std::path::Path;

use crate::{
    default_protected_paths, validate_factory_name, DeliverConfig, ExtraStages, FactoryError,
    FactoryLevel, FactoryRecipe, FactoryState, FactoryStore, LimitsConfig, ProofConfig,
    RECIPE_VERSION,
};

#[derive(Debug, Default)]
struct ExtractedMetadata {
    name: Option<String>,
    checks: Vec<String>,
    rules_file: Option<String>,
    notes: Option<String>,
}

/// Inspect an existing folder and import it into `store` as a Guarded factory recipe.
///
/// Recognizes:
/// - `factory.yaml` / `factory.yml`
/// - `factory.toml` / `.eva/factory.toml`
/// - `factory/README.md` alongside `factory/tasks/`
/// - a plain Git repository (`.git` directory or file)
///
/// Never overwrites an existing factory in `store` with the same name and never mutates the
/// imported folder on disk.
pub fn import_factory_from_folder(
    store: &FactoryStore,
    folder: &Path,
    name_override: Option<&str>,
) -> Result<FactoryRecipe, FactoryError> {
    if !folder.exists() {
        return Err(FactoryError::new(format!(
            "Folder '{}' does not exist.",
            folder.display()
        )));
    }
    if !folder.is_dir() {
        return Err(FactoryError::new(format!(
            "Path '{}' is not a folder.",
            folder.display()
        )));
    }

    let canonical_folder = crate::clean_canonical_path(folder);

    let yaml_path = first_existing_file(&[
        canonical_folder.join("factory.yaml"),
        canonical_folder.join("factory.yml"),
    ]);
    let toml_path = first_existing_file(&[
        canonical_folder.join("factory.toml"),
        canonical_folder.join(".eva").join("factory.toml"),
    ]);
    let has_factory_tasks = canonical_folder.join("factory").join("README.md").is_file()
        && canonical_folder.join("factory").join("tasks").is_dir();
    let has_git = canonical_folder.join(".git").exists();

    if yaml_path.is_none() && toml_path.is_none() && !has_factory_tasks && !has_git {
        return Err(FactoryError::new(format!(
            "Folder '{}' does not look like an existing factory or Git repository (no factory.yaml, factory.toml, factory/tasks/, or .git found).",
            canonical_folder.display()
        )));
    }

    let mut extracted = ExtractedMetadata::default();
    if let Some(p) = &toml_path {
        if let Ok(raw) = fs::read_to_string(p) {
            merge_extracted(&mut extracted, parse_toml_metadata(&raw));
        }
    }
    if let Some(p) = &yaml_path {
        if let Ok(raw) = fs::read_to_string(p) {
            merge_extracted(&mut extracted, parse_yaml_metadata(&raw));
        }
    }
    if extracted.rules_file.is_none() && has_factory_tasks {
        extracted.rules_file = Some("factory/README.md".to_string());
    }

    let name = resolve_factory_name(&canonical_folder, name_override, extracted.name.as_deref())?;

    if store.recipe_path(&name).exists() {
        return Err(FactoryError::new(format!(
            "A factory named '{name}' already exists; choose a different name."
        )));
    }

    let mut checks = extracted.checks;
    if checks.is_empty() {
        if let Ok(report) = eva_lookaround::look(&canonical_folder) {
            checks = report
                .proposed_check
                .commands
                .into_iter()
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty())
                .collect();
        }
    }
    if checks.is_empty() {
        checks.push("git status --short".to_string());
    }

    let protected_paths = default_protected_paths(&checks, extracted.rules_file.as_deref());
    let recipe = FactoryRecipe {
        version: RECIPE_VERSION,
        name,
        folder: canonical_folder.display().to_string(),
        rules_file: extracted.rules_file,
        checks,
        worker: "auto".to_string(),
        level: FactoryLevel::Guarded,
        repair_passes: FactoryLevel::Guarded.default_repair_passes(),
        deliver: DeliverConfig::own_branch(),
        limits: LimitsConfig::default(),
        plugins: Vec::new(),
        kits: Vec::new(),
        stages: ExtraStages::default(),
        protected_paths,
        proof: ProofConfig::default(),
        notes: extracted.notes,
        purpose: None,
        planner_model: None,
    };

    let mut state = FactoryState {
        checks_proven: false,
        keep_in_folder: false,
        folder_checksum: None,
    };
    store.save(&recipe, &mut state)?;
    Ok(recipe)
}

fn first_existing_file(candidates: &[std::path::PathBuf]) -> Option<std::path::PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

fn merge_extracted(dst: &mut ExtractedMetadata, src: ExtractedMetadata) {
    if dst.name.is_none() {
        dst.name = src.name;
    }
    if dst.checks.is_empty() {
        dst.checks = src.checks;
    }
    if dst.rules_file.is_none() {
        dst.rules_file = src.rules_file;
    }
    if dst.notes.is_none() {
        dst.notes = src.notes;
    }
}

fn resolve_factory_name(
    folder: &Path,
    name_override: Option<&str>,
    extracted_name: Option<&str>,
) -> Result<String, FactoryError> {
    if let Some(override_raw) = name_override.map(str::trim).filter(|s| !s.is_empty()) {
        validate_factory_name(override_raw)?;
        return Ok(override_raw.to_string());
    }
    let raw_candidate = extracted_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            folder
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "factory".to_string());
    let slug = slugify_factory_name(&raw_candidate);
    validate_factory_name(&slug)?;
    Ok(slug)
}

/// Convert an arbitrary folder or project name into a valid factory slug.
pub(crate) fn slugify_factory_name(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if ch == '_' {
            out.push('_');
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 64 {
        out.truncate(64);
        while out.ends_with('-') {
            out.pop();
        }
    }
    if out.is_empty() {
        "factory".to_string()
    } else {
        out
    }
}

fn parse_toml_metadata(raw: &str) -> ExtractedMetadata {
    let Ok(val) = toml::from_str::<toml::Value>(raw) else {
        return ExtractedMetadata::default();
    };
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let rules_file = val
        .get("rules_file")
        .or_else(|| val.get("rules"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let notes = val
        .get("notes")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let checks = extract_toml_string_list(&val, "checks")
        .or_else(|| extract_toml_string_list(&val, "commands"))
        .or_else(|| {
            val.get("verify")
                .and_then(|v| extract_toml_string_list(v, "commands"))
        })
        .unwrap_or_default();

    ExtractedMetadata {
        name,
        checks,
        rules_file,
        notes,
    }
}

fn extract_toml_string_list(val: &toml::Value, key: &str) -> Option<Vec<String>> {
    let field = val.get(key)?;
    if let Some(arr) = field.as_array() {
        let items: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        if !items.is_empty() {
            return Some(items);
        }
    } else if let Some(s) = field.as_str() {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return Some(vec![trimmed.to_string()]);
        }
    }
    None
}

/// Pure-Rust subset parser for `factory.yaml` / `factory.yml` extracting `name`, `checks`,
/// `commands`, `rules_file`/`rules`, and `notes`.
fn parse_yaml_metadata(raw: &str) -> ExtractedMetadata {
    let mut meta = ExtractedMetadata::default();
    let mut list_key: Option<(&str, usize)> = None;
    let mut checks_from_checks = Vec::new();
    let mut checks_from_commands = Vec::new();

    for raw_line in raw.lines() {
        let line_no_cr = raw_line.trim_end_matches('\r');
        let trimmed = line_no_cr.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line_no_cr.len() - line_no_cr.trim_start().len();

        if let Some((active_key, parent_indent)) = list_key {
            if indent > parent_indent || trimmed.starts_with("- ") || trimmed == "-" {
                if let Some(rest) = trimmed.strip_prefix('-') {
                    let item = strip_yaml_scalar(rest);
                    if !item.is_empty() {
                        if active_key == "checks" {
                            checks_from_checks.push(item);
                        } else if active_key == "commands" {
                            checks_from_commands.push(item);
                        }
                    }
                    continue;
                }
            }
            list_key = None;
        }

        let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k_raw.trim();
        let val = v_raw.trim();

        match key {
            "name" if indent == 0 && meta.name.is_none() => {
                let s = strip_yaml_scalar(val);
                if !s.is_empty() {
                    meta.name = Some(s);
                }
            }
            "rules_file" | "rules" if indent == 0 && meta.rules_file.is_none() => {
                let s = strip_yaml_scalar(val);
                if !s.is_empty() {
                    meta.rules_file = Some(s);
                }
            }
            "notes" if indent == 0 && meta.notes.is_none() => {
                let s = strip_yaml_scalar(val);
                if !s.is_empty() {
                    meta.notes = Some(s);
                }
            }
            "checks" | "commands" => {
                let target = if key == "checks" {
                    &mut checks_from_checks
                } else {
                    &mut checks_from_commands
                };
                if val.is_empty() || val.starts_with('#') {
                    list_key = Some((key, indent));
                } else if val.starts_with('[') && val.ends_with(']') {
                    for part in val[1..val.len() - 1].split(',') {
                        let item = strip_yaml_scalar(part);
                        if !item.is_empty() {
                            target.push(item);
                        }
                    }
                } else {
                    let item = strip_yaml_scalar(val);
                    if !item.is_empty() {
                        target.push(item);
                    }
                }
            }
            _ => {}
        }
    }

    meta.checks = if !checks_from_checks.is_empty() {
        checks_from_checks
    } else {
        checks_from_commands
    };
    meta
}

fn strip_yaml_scalar(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        return s[1..s.len() - 1].trim().to_string();
    }
    // Strip trailing inline comment preceded by whitespace.
    let without_comment = match s.find(" #") {
        Some(idx) => &s[..idx],
        None => s,
    };
    without_comment.trim().to_string()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "eva-factory-import-{prefix}-{}-{n}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create tempdir");
            Self { path: dir }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn import_from_factory_yaml_extracts_checks_and_defaults_to_guarded() {
        let eva_home = TempDir::new("yaml-home");
        let repo = TempDir::new("yaml-repo");
        fs::write(
            repo.path.join("factory.yaml"),
            "name: Demo Factory\nchecks:\n  - cargo test --locked\n  - \"cargo clippy --all-targets\"\nnotes: Imported legacy factory\n",
        )
        .unwrap();

        let store = FactoryStore::new(&eva_home.path);
        let recipe = import_factory_from_folder(&store, &repo.path, None).unwrap();

        assert_eq!(recipe.name, "demo-factory");
        assert_eq!(recipe.level, FactoryLevel::Guarded);
        assert_eq!(recipe.worker, "auto");
        assert_eq!(
            recipe.checks,
            vec![
                "cargo test --locked".to_string(),
                "cargo clippy --all-targets".to_string()
            ]
        );
        assert_eq!(recipe.notes.as_deref(), Some("Imported legacy factory"));

        let (loaded, state) = store.load("demo-factory").unwrap();
        assert_eq!(loaded, recipe);
        assert!(!state.checks_proven);
        assert!(!state.keep_in_folder);
        assert!(!repo.path.join(".eva").exists());
    }

    #[test]
    fn import_from_factory_tasks_layout_sets_rules_and_detects_checks() {
        let eva_home = TempDir::new("tasks-home");
        let repo = TempDir::new("tasks-repo");
        fs::create_dir_all(repo.path.join("factory").join("tasks")).unwrap();
        fs::write(
            repo.path.join("factory").join("README.md"),
            "# Demo Factory\n",
        )
        .unwrap();
        fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"demo-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        fs::create_dir_all(repo.path.join("src")).unwrap();
        fs::write(repo.path.join("src").join("lib.rs"), "pub fn ok() {}\n").unwrap();

        let store = FactoryStore::new(&eva_home.path);
        let recipe = import_factory_from_folder(&store, &repo.path, Some("demo-tasks")).unwrap();

        assert_eq!(recipe.name, "demo-tasks");
        assert_eq!(recipe.rules_file.as_deref(), Some("factory/README.md"));
        assert_eq!(recipe.level, FactoryLevel::Guarded);
        assert_eq!(recipe.worker, "auto");
        assert!(
            recipe.checks.iter().any(|c| c.contains("cargo")),
            "expected lookaround to propose a cargo check, got {:?}",
            recipe.checks
        );
    }

    #[test]
    fn import_from_plain_git_repo_uses_safe_fallback_check() {
        let eva_home = TempDir::new("git-home");
        let repo = TempDir::new("git-repo");
        fs::create_dir_all(repo.path.join(".git")).unwrap();

        let store = FactoryStore::new(&eva_home.path);
        let recipe = import_factory_from_folder(&store, &repo.path, None).unwrap();

        assert_eq!(recipe.level, FactoryLevel::Guarded);
        assert_eq!(recipe.worker, "auto");
        assert_eq!(recipe.checks, vec!["git status --short".to_string()]);
        assert!(store.recipe_path(&recipe.name).is_file());
    }

    #[test]
    fn import_rejects_duplicate_name_without_overwriting() {
        let eva_home = TempDir::new("dup-home");
        let repo1 = TempDir::new("dup-repo1");
        let repo2 = TempDir::new("dup-repo2");
        fs::write(
            repo1.path.join("factory.yaml"),
            "commands:\n  - make test\n",
        )
        .unwrap();
        fs::write(
            repo2.path.join("factory.yaml"),
            "commands:\n  - make other\n",
        )
        .unwrap();

        let store = FactoryStore::new(&eva_home.path);
        let first = import_factory_from_folder(&store, &repo1.path, Some("shared-name")).unwrap();
        let err = import_factory_from_folder(&store, &repo2.path, Some("shared-name")).unwrap_err();
        assert!(
            err.to_string().contains("already exists"),
            "unexpected error: {err}"
        );

        let (still_first, _) = store.load("shared-name").unwrap();
        assert_eq!(still_first.checks, first.checks);
        assert_eq!(still_first.folder, first.folder);
    }

    #[test]
    fn import_rejects_non_factory_non_git_folder() {
        let eva_home = TempDir::new("empty-home");
        let plain = TempDir::new("empty-dir");

        let store = FactoryStore::new(&eva_home.path);
        let err = import_factory_from_folder(&store, &plain.path, None).unwrap_err();
        assert!(
            err.to_string().contains("does not look like an existing factory"),
            "unexpected error: {err}"
        );
    }
}

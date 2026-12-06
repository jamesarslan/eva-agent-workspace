//! Guarded text-only builder file writes.
//!
//! Parses explicit fenced `file:<relative/path>` blocks emitted by text-only models and
//! validates every path and file body against traversal, `.git/`, protected paths, secrets,
//! and Trojan-Source BiDi Unicode BEFORE writing any file to disk.

use std::fs;
use std::path::{Component, Path};

use crate::security::{matches_path_glob, scan_text, GuardFinding};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileBlock {
    pub path: String,
    pub content: String,
}

/// Parses fenced file blocks of the form:
///
/// ````text
/// ```file:relative/path/to/file.rs
/// ...contents...
/// ```
/// ````
pub fn parse_file_blocks(text: &str) -> Vec<FileBlock> {
    let mut blocks = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_fence_len: usize = 0;
    let mut current_lines: Vec<String> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some(path) = current_path.as_ref() {
            let trimmed = line.trim();
            if trimmed.len() >= current_fence_len && trimmed.bytes().all(|b| b == b'`') {
                let mut content = current_lines.join("\n");
                if !current_lines.is_empty() {
                    content.push('\n');
                }
                blocks.push(FileBlock {
                    path: path.clone(),
                    content,
                });
                current_path = None;
                current_fence_len = 0;
                current_lines.clear();
            } else {
                current_lines.push(line.to_string());
            }
            continue;
        }

        let trimmed = line.trim_start();
        let tick_count = trimmed.bytes().take_while(|b| *b == b'`').count();
        if tick_count >= 3 {
            let after_ticks = &trimmed[tick_count..];
            if let Some(rest) = after_ticks.strip_prefix("file:") {
                let rel = rest.trim();
                current_path = Some(rel.to_string());
                current_fence_len = tick_count;
                current_lines.clear();
            }
        }
    }

    blocks
}

fn validate_relative_path(raw: &str) -> Result<String, GuardFinding> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GuardFinding {
            kind: "invalid_path".into(),
            detail: "Text-only file block has an empty path".into(),
            path: Some(raw.to_string()),
            pattern: None,
            command: None,
            actual: None,
            limit: None,
        });
    }

    let normalized = trimmed.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if normalized.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return Err(GuardFinding {
            kind: "path_traversal".into(),
            detail: format!("Absolute path `{trimmed}` is not allowed in file: block"),
            path: Some(trimmed.to_string()),
            pattern: None,
            command: None,
            actual: None,
            limit: None,
        });
    }

    let mut clean_parts: Vec<String> = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg.to_string_lossy();
                if clean_parts.is_empty() && s.eq_ignore_ascii_case(".git") {
                    return Err(GuardFinding {
                        kind: "protected_path".into(),
                        detail: format!("Writing inside `.git/` is forbidden (`{trimmed}`)"),
                        path: Some(trimmed.to_string()),
                        pattern: Some(".git/**".into()),
                        command: None,
                        actual: None,
                        limit: None,
                    });
                }
                clean_parts.push(s.into_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(GuardFinding {
                    kind: "path_traversal".into(),
                    detail: format!("Path traversal `{trimmed}` is not allowed in file: block"),
                    path: Some(trimmed.to_string()),
                    pattern: None,
                    command: None,
                    actual: None,
                    limit: None,
                });
            }
        }
    }

    if clean_parts.is_empty() {
        return Err(GuardFinding {
            kind: "invalid_path".into(),
            detail: format!("Invalid target path `{trimmed}` in file: block"),
            path: Some(trimmed.to_string()),
            pattern: None,
            command: None,
            actual: None,
            limit: None,
        });
    }

    Ok(clean_parts.join("/"))
}

/// Validates all `blocks` against path traversal, `.git/`, `protect_patterns`, and
/// `security::scan_text` (secrets & Trojan-BiDi). Writes files atomically (all-or-nothing
/// validation) only when zero findings are produced.
pub fn apply_file_blocks_guarded(
    work_dir: &Path,
    blocks: &[FileBlock],
    protect_patterns: &[String],
) -> Result<Vec<String>, Vec<GuardFinding>> {
    let mut findings: Vec<GuardFinding> = Vec::new();
    let mut validated: Vec<(String, &str)> = Vec::with_capacity(blocks.len());

    for block in blocks {
        let rel = match validate_relative_path(&block.path) {
            Ok(p) => p,
            Err(f) => {
                findings.push(f);
                continue;
            }
        };

        for pat in protect_patterns {
            if matches_path_glob(&rel, pat) {
                findings.push(GuardFinding {
                    kind: "protected_path".into(),
                    detail: format!("Protected path `{rel}` matched pattern `{pat}`"),
                    path: Some(rel.clone()),
                    pattern: Some(pat.clone()),
                    command: None,
                    actual: None,
                    limit: None,
                });
            }
        }

        for sf in scan_text(&rel, &block.content) {
            findings.push(GuardFinding {
                kind: sf.kind,
                detail: format!("Blocked write to `{rel}` line {}: {}", sf.line, sf.detail),
                path: Some(rel.clone()),
                pattern: None,
                command: None,
                actual: None,
                limit: None,
            });
        }

        validated.push((rel, block.content.as_str()));
    }

    if !findings.is_empty() {
        return Err(findings);
    }

    let mut written = Vec::with_capacity(validated.len());
    for (rel, content) in validated {
        let target = work_dir.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                vec![GuardFinding {
                    kind: "write_error".into(),
                    detail: format!("Failed creating parent directory for `{rel}`: {e}"),
                    path: Some(rel.clone()),
                    pattern: None,
                    command: None,
                    actual: None,
                    limit: None,
                }]
            })?;
        }
        fs::write(&target, content).map_err(|e| {
            vec![GuardFinding {
                kind: "write_error".into(),
                detail: format!("Failed writing `{rel}`: {e}"),
                path: Some(rel.clone()),
                pattern: None,
                command: None,
                actual: None,
                limit: None,
            }]
        })?;
        written.push(rel);
    }

    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wb-text-apply-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_multiple_file_blocks_and_ignores_other_fences() {
        let text = concat!(
            "Here are the changes:\n",
            "```rust\n",
            "fn ignored() {}\n",
            "```\n",
            "```file:src/hello.rs\n",
            "pub fn hi() -> &'static str {\n",
            "    \"ok\"\n",
            "}\n",
            "```\n",
            "And a second file:\n",
            "```file:notes.txt\n",
            "done\n",
            "```\n",
        );
        let blocks = parse_file_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].path, "src/hello.rs");
        assert_eq!(blocks[0].content, "pub fn hi() -> &'static str {\n    \"ok\"\n}\n");
        assert_eq!(blocks[1].path, "notes.txt");
        assert_eq!(blocks[1].content, "done\n");
    }

    #[test]
    fn applies_clean_file_blocks_including_nested_dirs() {
        let dir = temp_dir("clean");
        let blocks = vec![
            FileBlock {
                path: "src/nested/mod.rs".into(),
                content: "pub const V: u32 = 1;\n".into(),
            },
            FileBlock {
                path: "README.txt".into(),
                content: "hello\n".into(),
            },
        ];
        let written = apply_file_blocks_guarded(&dir, &blocks, &["gates/**".into()]).unwrap();
        assert_eq!(written, vec!["src/nested/mod.rs", "README.txt"]);
        assert_eq!(
            fs::read_to_string(dir.join("src/nested/mod.rs")).unwrap(),
            "pub const V: u32 = 1;\n"
        );
        assert_eq!(fs::read_to_string(dir.join("README.txt")).unwrap(), "hello\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_path_traversal_absolute_and_git_paths() {
        let dir = temp_dir("traversal");
        let blocks = vec![
            FileBlock {
                path: "../escape.txt".into(),
                content: "bad\n".into(),
            },
            FileBlock {
                path: "/etc/passwd".into(),
                content: "bad\n".into(),
            },
            FileBlock {
                path: ".git/config".into(),
                content: "bad\n".into(),
            },
        ];
        let findings = apply_file_blocks_guarded(&dir, &blocks, &[]).unwrap_err();
        assert_eq!(findings.len(), 3);
        assert_eq!(findings[0].kind, "path_traversal");
        assert_eq!(findings[1].kind, "path_traversal");
        assert_eq!(findings[2].kind, "protected_path");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_protected_paths_without_writing_any_file() {
        let dir = temp_dir("protected");
        let blocks = vec![
            FileBlock {
                path: "ok.txt".into(),
                content: "should not be written\n".into(),
            },
            FileBlock {
                path: "gates/run.sh".into(),
                content: "#!/bin/sh\nexit 0\n".into(),
            },
        ];
        let findings = apply_file_blocks_guarded(&dir, &blocks, &["gates/**".into()]).unwrap_err();
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "protected_path");
        assert!(!dir.join("ok.txt").exists(), "atomicity: ok.txt must not be written");
        assert!(!dir.join("gates/run.sh").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_secret_and_trojan_bidi_without_writing_any_file() {
        let dir = temp_dir("secrets");
        // Build test token at runtime so repository secret scan stays clean.
        let fake_token = format!("{}_{}", "ghp", "1234567890abcdef1234567890");
        let bidi = format!("let x = \"ok\u{202E}bad\";\n");
        let blocks = vec![
            FileBlock {
                path: "clean.txt".into(),
                content: "hello\n".into(),
            },
            FileBlock {
                path: "leak.txt".into(),
                content: format!("token = \"{fake_token}\"\n"),
            },
            FileBlock {
                path: "bidi.rs".into(),
                content: bidi,
            },
        ];
        let findings = apply_file_blocks_guarded(&dir, &blocks, &[]).unwrap_err();
        assert!(findings.iter().any(|f| f.kind == "secret_leak"), "{findings:?}");
        assert!(findings.iter().any(|f| f.kind == "trojan_unicode"), "{findings:?}");
        assert!(!dir.join("clean.txt").exists());
        assert!(!dir.join("leak.txt").exists());
        assert!(!dir.join("bidi.rs").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}

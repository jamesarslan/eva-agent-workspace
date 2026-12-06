//! Risk detection: secret filenames, workspace secret-pattern scanning, large files,
//! submodules, and missing tests.

use std::collections::BTreeSet;
use std::path::Path;

use crate::types::{BuildTool, FileSizeEntry, Risk, RiskKind};
use crate::wb_security;

const SECRET_EXTENSIONS: &[&str] = &["pem", "key", "p12", "pfx", "jks", "keystore", "kdbx"];

const SECRET_EXACT_NAMES: &[&str] = &[
    ".env",
    "id_rsa",
    "id_ed25519",
    "id_dsa",
    "id_ecdsa",
    ".htpasswd",
    ".netrc",
    ".pgpass",
    "credentials.json",
    "secrets.json",
    "secrets.yml",
    "secrets.yaml",
    "secrets.toml",
    "secret.json",
    "secret.yml",
    "secret.yaml",
    "master.key",
    "service-account.json",
    "service_account.json",
];

const ENV_SAFE_SUFFIXES: &[&str] = &[".example", ".sample", ".template", ".dist", ".schema"];

/// Returns `true` when the file name itself looks like a secret or credential file.
/// Such files are never read for contents and are reported by path only.
pub fn is_secret_filename(rel_path: &str) -> bool {
    let file_name = Path::new(rel_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(rel_path);
    let lower = file_name.to_ascii_lowercase();

    if SECRET_EXACT_NAMES.contains(&lower.as_str()) {
        return true;
    }

    if lower.starts_with(".env.") && !ENV_SAFE_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        return true;
    }

    if (lower.starts_with("service-account-") || lower.starts_with("service_account_"))
        && lower.ends_with(".json")
    {
        return true;
    }

    if let Some(ext) = Path::new(&lower).extension().and_then(|e| e.to_str()) {
        if SECRET_EXTENSIONS.contains(&ext) {
            return true;
        }
    }

    false
}

/// Scan non-secret text using the workspace's own `wb` secret scanner.
/// Returns distinct finding kinds (`"secret_leak"`, `"trojan_unicode"`) without any matched content.
pub fn scan_text_for_secret_kinds(rel_path: &str, text: &str) -> Vec<String> {
    let findings = wb_security::scan_text(rel_path, text);
    let mut kinds = BTreeSet::new();
    for finding in findings {
        kinds.insert(finding.kind);
    }
    kinds.into_iter().collect()
}

/// Assemble the ordered list of repository risks.
pub fn build_risks(
    secret_files: &[String],
    secret_pattern_hits: &[(String, Vec<String>)],
    large_files: &[FileSizeEntry],
    has_gitmodules: bool,
    has_tests: bool,
    build_tools: &[BuildTool],
) -> Vec<Risk> {
    let mut risks = Vec::new();

    for path in secret_files {
        risks.push(Risk {
            kind: RiskKind::SecretFile,
            summary: format!("File name looks like a secret: {path}"),
            evidence: vec![path.clone()],
        });
    }

    for (path, kinds) in secret_pattern_hits {
        let label = if kinds.iter().any(|k| k == "secret_leak")
            && kinds.iter().any(|k| k == "trojan_unicode")
        {
            "Secret pattern and suspicious Unicode detected"
        } else if kinds.iter().any(|k| k == "trojan_unicode") {
            "Suspicious bidirectional or invisible Unicode detected"
        } else {
            "Secret pattern detected"
        };
        risks.push(Risk {
            kind: RiskKind::SecretPattern,
            summary: format!("{label} in {path}"),
            evidence: vec![path.clone()],
        });
    }

    for entry in large_files {
        risks.push(Risk {
            kind: RiskKind::LargeFile,
            summary: format!("Very large file: {} ({} bytes)", entry.path, entry.bytes),
            evidence: vec![entry.path.clone()],
        });
    }

    if has_gitmodules {
        risks.push(Risk {
            kind: RiskKind::Submodule,
            summary: "Repository uses git submodules (.gitmodules)".to_string(),
            evidence: vec![".gitmodules".to_string()],
        });
    }

    let any_tool_has_test = build_tools.iter().any(|t| t.test.is_some());
    if !has_tests && !any_tool_has_test {
        risks.push(Risk {
            kind: RiskKind::NoTestsFound,
            summary: "No test files or test commands were found".to_string(),
            evidence: Vec::new(),
        });
    } else if !has_tests {
        risks.push(Risk {
            kind: RiskKind::NoTestsFound,
            summary: "No test files were found in the folder".to_string(),
            evidence: Vec::new(),
        });
    }

    risks
}

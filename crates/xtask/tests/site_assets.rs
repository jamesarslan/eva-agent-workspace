//! Validation tests for the static landing site under `site/` and its GitHub Pages workflow.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use xtask::workspace_root;

const SITE_TEXT_FILES: &[&str] = &["site/index.html", "site/styles.css", "site/app.js"];

const REQUIRED_BRAND_ASSETS: &[&str] = &[
    "site/assets/eva-mark.svg",
    "site/assets/eva-mark-light.svg",
    "site/assets/eva-app-dark.svg",
    "site/assets/eva-192.png",
    "site/assets/eva-512.png",
];

fn read_repo_file(root: &Path, rel: &str) -> String {
    let path = root.join(rel);
    assert!(path.is_file(), "missing required file: {rel}");
    let content = fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
    assert!(!content.trim().is_empty(), "file must not be empty: {rel}");
    content
}

fn extract_local_asset_refs(content: &str) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    let bytes = content.as_bytes();
    let needle = b"assets/";
    let mut i = 0;
    while i + needle.len() <= bytes.len() {
        if &bytes[i..i + needle.len()] == needle {
            let mut end = i + needle.len();
            while end < bytes.len() {
                let b = bytes[end];
                if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/') {
                    end += 1;
                } else {
                    break;
                }
            }
            if end > i + needle.len() {
                refs.insert(content[i..end].to_string());
            }
            i = end;
        } else {
            i += 1;
        }
    }
    refs
}

#[test]
fn site_assets_exist_and_have_no_trackers_or_secrets() {
    let root = workspace_root().expect("workspace_root");

    // Constructed via concat! so this test file never triggers secret scanners.
    let forbidden_secrets: &[&str] = &[
        concat!("sk-", "or-v1-"),
        concat!("sk-", "ant-"),
        concat!("sk-", "proj-"),
        concat!("gh", "p_"),
        concat!("gh", "o_"),
        concat!("AK", "IA"),
        concat!("-----BEGIN ", "PRIVATE KEY-----"),
    ];

    let forbidden_external: &[&str] = &[
        "google-analytics",
        "googletagmanager",
        "plausible",
        "fonts.googleapis",
        "fonts.gstatic",
        "cdn.jsdelivr",
        "unpkg.com",
        "cdnjs.cloudflare",
    ];

    let mut all_asset_refs = BTreeSet::new();

    for rel in SITE_TEXT_FILES {
        let content = read_repo_file(&root, rel);
        let lower = content.to_ascii_lowercase();

        for tracker in forbidden_external {
            assert!(
                !lower.contains(tracker),
                "{rel} must not reference external tracker/CDN `{tracker}`"
            );
        }

        for secret in forbidden_secrets {
            assert!(
                !content.contains(secret),
                "{rel} contains forbidden secret pattern"
            );
        }

        for ch in content.chars() {
            assert!(
                !matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'),
                "{rel} contains BiDi control character U+{:04X}",
                ch as u32
            );
        }

        assert!(
            !content.contains("/Users/") && !content.contains("C:\\Users\\"),
            "{rel} contains a personal home path"
        );
        for line in content.lines() {
            if let Some(idx) = line.find("/home/") {
                let after = &line[idx + "/home/".len()..];
                let ok = after.starts_with("user") || after.starts_with("eva");
                assert!(ok, "{rel} contains non-neutral /home/ path: {line}");
            }
        }

        all_asset_refs.extend(extract_local_asset_refs(&content));
    }

    // Enforce zero unsafe DOM sinks in HTML and JS.
    for rel in ["site/index.html", "site/app.js"] {
        let content = read_repo_file(&root, rel);
        for sink in ["innerHTML", "outerHTML", "document.write"] {
            assert!(
                !content.contains(sink),
                "{rel} must not use `{sink}`"
            );
        }
    }

    // Every required brand asset exists and is non-empty.
    for rel in REQUIRED_BRAND_ASSETS {
        let path = root.join(rel);
        assert!(path.is_file(), "missing required brand asset: {rel}");
        let meta = fs::metadata(&path).unwrap_or_else(|e| panic!("stat failed for {rel}: {e}"));
        assert!(meta.len() > 0, "brand asset must not be empty: {rel}");
    }

    // Every local `assets/*` reference in site/ resolves to a real non-empty file.
    assert!(
        !all_asset_refs.is_empty(),
        "site/ must reference local brand assets under assets/"
    );
    for asset_rel in &all_asset_refs {
        let full = root.join("site").join(asset_rel);
        assert!(
            full.is_file(),
            "referenced local asset does not exist: site/{asset_rel}"
        );
        let meta = fs::metadata(&full)
            .unwrap_or_else(|e| panic!("stat failed for site/{asset_rel}: {e}"));
        assert!(
            meta.len() > 0,
            "referenced local asset must not be empty: site/{asset_rel}"
        );
    }
}

#[test]
fn pages_workflow_exists_and_deploys_site() {
    let root = workspace_root().expect("workspace_root");
    let workflow = read_repo_file(&root, ".github/workflows/pages.yml");

    for needle in [
        "workflow_dispatch",
        "actions/upload-pages-artifact",
        "actions/deploy-pages",
        "path: site",
    ] {
        assert!(
            workflow.contains(needle),
            ".github/workflows/pages.yml missing `{needle}`"
        );
    }
}

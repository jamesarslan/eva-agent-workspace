//! Validation tests for the static landing site under `site/` and its GitHub Pages workflow.
#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use xtask::workspace_root;

const SITE_TEXT_FILES: &[&str] = &[
    "site/index.html",
    "site/guide/index.html",
    "site/demos/index.html",
    "site/demos/demos.css",
    "site/styles.css",
    "site/app.js",
    "site/docs.css",
    "site/docs.js",
    "site/moved-docs.txt",
    "site/index.md",
    "site/AGENTS.md",
    "site/llm.txt",
    "site/llms.txt",
    "site/llms-full.txt",
    "site/robots.txt",
    "site/sitemap.xml",
];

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
    for rel in ["site/index.html", "site/guide/index.html", "site/demos/index.html", "site/app.js", "site/docs.js"] {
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

#[test]
fn field_test_includes_downloads_and_script_free_examples() {
    let root = workspace_root().expect("workspace_root");
    let page = read_repo_file(&root, "site/demos/index.html");
    let home = read_repo_file(&root, "site/index.html");
    assert!(home.contains(r#"href="demos/""#));
    assert!(page.contains(r#"controls playsinline muted preload="none""#));
    assert!(page.contains("Read the walkthrough"));
    assert_eq!(page.matches(r#"<details id="case-"#).count(), 16);
    for id in ["plan", "paper", "remote"] {
        assert!(home.contains(&format!("demos/#case-{id}")));
        assert!(page.contains(&format!(r#"<details id="case-{id}""#)));
    }

    for (name, magic) in [
        ("two-projects.webp", b"RIFF".as_slice()),
        ("Eva-Field-Test.zip", b"PK\x03\x04"),
        ("plan.png", b"\x89PNG"),
        ("review.png", b"\x89PNG"),
        ("analyst.png", b"\x89PNG"),
        ("reviewer.png", b"\x89PNG"),
    ] {
        let bytes = fs::read(root.join("site/demos").join(name)).unwrap();
        assert!(page.contains(name) && bytes.starts_with(magic), "{name}");
    }
    let movie = fs::read(root.join("site/demos/two-projects.mp4")).unwrap();
    assert!(page.contains(r#"src="two-projects.mp4""#));
    assert_eq!(movie.get(4..8), Some(b"ftyp".as_slice()));
}

#[test]
fn discovery_links_cover_the_install_guide_and_the_advertised_version() {
    let root = workspace_root().expect("workspace_root");
    let site = "https://jamesarslan.github.io/eva-agent-workspace/";
    let sitemap = read_repo_file(&root, "site/sitemap.xml");
    let robots = read_repo_file(&root, "site/robots.txt");
    assert_eq!(read_repo_file(&root, "site/llm.txt"), read_repo_file(&root, "site/llms.txt"));
    assert!(robots.contains(&format!("Sitemap: {site}sitemap.xml")));
    for (file, path) in [
        ("site/index.html", ""),
        ("site/guide/index.html", "guide/"),
        ("site/demos/index.html", "demos/"),
    ] {
        let page = read_repo_file(&root, file);
        assert!(page.contains(&format!(r#"rel="canonical" href="{site}{path}""#)));
        assert!(sitemap.contains(&format!("<loc>{site}{path}</loc>")));
        assert!(page.contains(r#"name="description""#));
        assert_eq!(page.matches("<h1").count(), 1);
    }
    let page = read_repo_file(&root, "site/index.html");
    let version = env!("CARGO_PKG_VERSION");
    assert!(page.contains(&format!(r#"itemprop="softwareVersion" content="{version}""#)));
    assert!(page.contains(r#"id="inside-eva""#));
    for name in ["agents-dark", "market-dark", "usage", "work", "models", "plugins", "watch-factory", "local-models", "work-start"] {
        let asset = format!("assets/screens/{name}.png");
        assert!(page.contains(&format!(r#"href="{asset}""#)));
        assert_eq!(
            fs::read(root.join(format!("site/{asset}"))).unwrap(),
            fs::read(root.join(format!("docs/images/{name}.png"))).unwrap(),
            "refresh the {name} screen from the documentation"
        );
    }
    assert_eq!(
        fs::read(root.join("brand/social-preview.png")).unwrap(),
        fs::read(root.join("site/assets/eva-workflow.png")).unwrap(),
        "the repository and website previews must agree"
    );
    assert!(page.contains(r#"id="watch-factory""#));
    assert_eq!(page.matches("<li data-icon=").count(), 9);
    for file in ["site/llms.txt", "site/llms-full.txt", "site/AGENTS.md", "site/index.md", "site/guide/index.html"] {
        let text = read_repo_file(&root, file);
        assert!(text.contains(&format!("v{version}")), "{file} needs a release update");
    }
}

#[test]
fn both_walkthroughs_have_posters_captions_and_readable_transcripts_in_each_language() {
    let root = workspace_root().expect("workspace_root");
    let page = read_repo_file(&root, "site/index.html");
    let sitemap = read_repo_file(&root, "site/sitemap.xml");
    for (name, seconds) in [("check-again", 36), ("choose-a-machine", 32)] {
        assert!(page.contains(&format!(r#"itemprop="duration" content="PT{seconds}S""#)));
        for language in ["en", "sv"] {
            let stem = format!("assets/{name}-{language}");
            for ext in ["mp4", "txt", "vtt"] {
                assert!(page.contains(&format!(r#""{stem}.{ext}""#)), "missing {stem}.{ext}");
            }
            assert!(sitemap.contains(&format!("{stem}.webp</video:thumbnail_loc>")));
            assert!(sitemap.contains(&format!("{stem}.mp4</video:content_loc>")));
            let file = |ext| root.join(format!("site/{stem}.{ext}"));
            let video = fs::read(file("mp4")).unwrap();
            let poster = fs::read(file("webp")).unwrap();
            assert_eq!(video.get(4..8), Some(b"ftyp".as_slice()));
            assert_eq!(poster.get(8..12), Some(b"WEBP".as_slice()));
            let captions = fs::read_to_string(file("vtt")).unwrap();
            assert!(captions.starts_with("WEBVTT"));
            assert!(captions.contains(&format!("--> 00:00:{seconds}.000")));
            let transcript = fs::read_to_string(file("txt")).unwrap();
            assert!(transcript.contains("00:00"));
            assert!(transcript.lines().filter(|line| line.starts_with("00:")).count() >= 5);
        }
    }
}

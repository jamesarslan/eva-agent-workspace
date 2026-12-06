#![forbid(unsafe_code)]

mod common;

use std::cell::RefCell;

use serde_json::{json, Value};
use tempfile::TempDir;

use common::{
    fake_toolchain_reply, fixture_metadata, set_package_field, APACHE_TEXT, FIXTURE_TRIPLE,
    MIT_TEXT,
};
use xtask::notices::{
    disallowed_licences, generate_notices, normalise_licence_text, notices_from_metadata,
    third_party_packages,
};
use xtask::runner::{CommandOutput, CommandRunner, CommandSpec};

struct FakeRunner {
    metadata: String,
    calls: RefCell<Vec<CommandSpec>>,
}

impl CommandRunner for FakeRunner {
    fn run(&self, spec: &CommandSpec) -> Result<CommandOutput, String> {
        self.calls.borrow_mut().push(spec.clone());
        fake_toolchain_reply(spec, &self.metadata)
            .ok_or_else(|| format!("unexpected program: {}", spec.program))
    }
}

fn render(meta: &Value) -> Result<String, String> {
    notices_from_metadata(&meta.to_string(), FIXTURE_TRIPLE)
}

#[test]
fn graph_walk_keeps_normal_dependencies_of_the_shipped_programs_only() {
    let tmp = TempDir::new().unwrap();
    let meta = fixture_metadata(tmp.path());
    let packages = third_party_packages(&meta.to_string()).expect("walk graph");
    let listed: Vec<String> = packages
        .iter()
        .map(|p| format!("{} {}", p.name, p.version))
        .collect();
    assert_eq!(
        listed,
        vec![
            "alpha 0.9.0",
            "alpha 0.10.0",
            "alpha 1.0.0",
            "beta 0.2.0",
            "delta 1.1.0",
            "epsilon 0.1.0",
            "gamma 2.0.0",
        ]
    );

    let text = render(&meta).expect("render");
    for absent in [
        "dev-only",
        "dev-child",
        "build-only",
        "tool-only",
        "demo-cli",
        "ws-core",
    ] {
        assert!(
            !text.contains(absent),
            "`{absent}` must not be listed:\n{text}"
        );
    }
    assert!(
        !text.contains("Readme text"),
        "README.md is not a licence file"
    );
    assert!(
        !text.contains("Nested licence"),
        "only top-level files are read"
    );
}

#[test]
fn graph_walk_needs_a_package_for_every_shipped_program() {
    let tmp = TempDir::new().unwrap();
    let mut meta = fixture_metadata(tmp.path());
    for pkg in meta["packages"].as_array_mut().unwrap() {
        if pkg["name"] == "demo-evals" {
            pkg["targets"] = json!([{"name": "demo_evals", "kind": ["lib"]}]);
        }
    }
    let err = third_party_packages(&meta.to_string()).unwrap_err();
    assert!(err.contains("`eva-evals`"), "unexpected err: {err}");
}

#[test]
fn identical_licence_texts_are_printed_once() {
    let tmp = TempDir::new().unwrap();
    let text = render(&fixture_metadata(tmp.path())).expect("render");

    let apache = APACHE_TEXT.trim_end();
    assert_eq!(
        text.matches(apache).count(),
        1,
        "Apache text must appear once:\n{text}"
    );
    assert!(
        text.contains(
            "Applies to:\n  alpha 0.9.0 (LICENSE-APACHE)\n  alpha 0.10.0 (License.txt)\n  alpha 1.0.0 (LICENSE-APACHE)\n"
        ),
        "grouped list missing:\n{text}"
    );
    assert_eq!(text.matches(MIT_TEXT.trim_end()).count(), 1);
    assert!(text.contains("Applies to:\n  alpha 1.0.0 (LICENSE-MIT)\n"));
    assert!(text.contains("Applies to:\n  beta 0.2.0 (COPYING)\n"));
    assert!(
        text.contains("Copyright \u{fffd} beta authors"),
        "non-UTF-8 text is decoded lossily"
    );
    assert!(text.contains("Applies to:\n  beta 0.2.0 (NOTICE)\n"));
    assert!(text.contains("Applies to:\n  delta 1.1.0 (legal/terms.txt)\n"));
    assert!(text.contains("Applies to:\n  epsilon 0.1.0 (UNLICENSE)\n"));
    assert!(text.contains("It names 7 packages and gives 6 distinct licence texts."));
}

#[test]
fn package_list_and_packages_without_licence_files() {
    let tmp = TempDir::new().unwrap();
    let text = render(&fixture_metadata(tmp.path())).expect("render");

    assert!(text.contains(
        "alpha 1.0.0\n  Licence: MIT OR Apache-2.0\n  Repository: https://example.com/alpha\n"
    ));
    assert!(text.contains("alpha 0.9.0\n  Licence: MIT/Apache-2.0\n\n"));
    assert!(text.contains("delta 1.1.0\n  Licence: see licence file\n"));
    assert!(text.contains("Eva itself is under the licence in the LICENSE file."));
    assert!(text.contains(&format!("for the target {FIXTURE_TRIPLE}.")));

    let section = text
        .split("Packages that ship no licence file (1)\n")
        .nth(1)
        .expect("section for packages without a licence file");
    let section = section.split("Licence texts (").next().unwrap();
    assert!(section.contains(
        "gamma 2.0.0\n  Licence: MIT\n  Authors: Demo Author <demo@example.com>, Second Author\n"
    ));
    assert!(!section.contains("alpha"));
}

#[test]
fn output_is_deterministic_and_has_no_local_paths() {
    let first_dir = TempDir::new().unwrap();
    let second_dir = TempDir::new().unwrap();
    let first = render(&fixture_metadata(first_dir.path())).expect("first render");
    let again = render(&fixture_metadata(first_dir.path())).expect("second render");
    let elsewhere = render(&fixture_metadata(second_dir.path())).expect("render elsewhere");

    assert_eq!(first, again);
    assert_eq!(
        first, elsewhere,
        "the folder the sources sit in must not change the text"
    );
    assert!(!first.contains('\r'), "only LF line endings");
    assert!(first.ends_with('\n') && !first.ends_with("\n\n\n"));
    for dir in [first_dir.path(), second_dir.path()] {
        let raw = dir.to_string_lossy().into_owned();
        assert!(!first.contains(&raw), "contains `{raw}`");
        assert!(!first.contains(&raw.replace('\\', "/")), "contains `{raw}`");
    }
    for marker in [
        "registry",
        "Cargo.toml\n",
        "/home/",
        "/Users/",
        ":\\",
        "/tmp/",
    ] {
        assert!(!first.contains(marker), "contains `{marker}`");
    }
}

#[test]
fn generate_notices_asks_rustc_for_the_target_and_filters_metadata_by_it() {
    let tmp = TempDir::new().unwrap();
    let meta = fixture_metadata(tmp.path()).to_string();
    let runner = FakeRunner {
        metadata: meta.clone(),
        calls: RefCell::new(Vec::new()),
    };
    let text = generate_notices(&runner, tmp.path()).expect("generate");
    assert_eq!(text, notices_from_metadata(&meta, FIXTURE_TRIPLE).unwrap());

    let calls = runner.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].program, "rustc");
    assert_eq!(calls[0].args, vec!["-vV"]);
    assert_eq!(calls[1].program, "cargo");
    assert_eq!(
        calls[1].args,
        vec![
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--filter-platform",
            FIXTURE_TRIPLE
        ]
    );
    assert_eq!(calls[1].cwd, tmp.path());
}

#[test]
fn missing_licence_information_fails_and_names_the_package() {
    let tmp = TempDir::new().unwrap();
    let mut meta = fixture_metadata(tmp.path());
    set_package_field(&mut meta, "gamma", "license", Value::Null);
    let err = render(&meta).unwrap_err();
    assert_eq!(
        err,
        "Third-party package `gamma 2.0.0` gives no licence information, so it cannot be shipped."
    );
}

#[test]
fn disallowed_licence_fails_and_names_the_package() {
    let tmp = TempDir::new().unwrap();
    let mut meta = fixture_metadata(tmp.path());
    set_package_field(&mut meta, "gamma", "license", json!("MIT AND GPL-3.0-only"));
    let err = render(&meta).unwrap_err();
    assert!(err.contains("`gamma 2.0.0`"), "unexpected err: {err}");
    assert!(
        err.contains("GPL-3.0-only is not on the allowed list"),
        "unexpected err: {err}"
    );
    assert!(!err.contains('\n'));

    // One allowed side of an OR is enough.
    set_package_field(&mut meta, "gamma", "license", json!("GPL-3.0-only OR MIT"));
    render(&meta).expect("an OR with an allowed side passes");

    set_package_field(&mut meta, "gamma", "license", json!("MIT OR"));
    let err = render(&meta).unwrap_err();
    assert!(
        err.contains("`gamma 2.0.0`") && err.contains("could not be read"),
        "{err}"
    );
}

#[test]
fn licence_expressions_follow_the_allow_list() {
    for allowed in [
        "MIT",
        "mit",
        "MIT OR Apache-2.0",
        "MIT/Apache-2.0",
        "MIT / Apache-2.0",
        "(MIT OR Apache-2.0) AND Unicode-3.0",
        "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
        "Apache-2.0 WITH LLVM-exception",
        "MIT AND BSD-3-Clause",
        "CC0-1.0 OR MIT-0 OR Apache-2.0",
        "0BSD OR MIT OR Apache-2.0",
        "MPL-2.0",
        "Zlib",
        "BSL-1.0",
        "CDLA-Permissive-2.0",
        "Unicode-DFS-2016",
        "OpenSSL",
        "Unlicense OR MIT",
        "GPL-2.0-or-later OR MIT",
    ] {
        assert_eq!(
            disallowed_licences(allowed).unwrap(),
            Vec::<String>::new(),
            "{allowed}"
        );
    }

    let cases: [(&str, &[&str]); 8] = [
        ("GPL-3.0-only", &["GPL-3.0-only"]),
        ("AGPL-3.0", &["AGPL-3.0"]),
        ("LGPL-2.1-or-later", &["LGPL-2.1-or-later"]),
        ("SSPL-1.0", &["SSPL-1.0"]),
        ("CC-BY-NC-4.0", &["CC-BY-NC-4.0"]),
        ("MIT AND GPL-2.0", &["GPL-2.0"]),
        (
            "GPL-2.0 WITH Classpath-exception-2.0",
            &["GPL-2.0 WITH Classpath-exception-2.0"],
        ),
        ("(GPL-2.0 OR LGPL-3.0) AND MIT", &["GPL-2.0", "LGPL-3.0"]),
    ];
    for (expr, blocking) in cases {
        assert_eq!(
            disallowed_licences(expr).unwrap(),
            blocking.to_vec(),
            "{expr}"
        );
    }

    for broken in [
        "",
        "MIT OR",
        "(MIT",
        "MIT)",
        "MIT Apache-2.0",
        "Apache-2.0 WITH",
    ] {
        assert!(
            disallowed_licences(broken).is_err(),
            "`{broken}` should not parse"
        );
    }
}

#[test]
fn licence_texts_are_normalised_before_grouping() {
    assert_eq!(normalise_licence_text(b"a\r\nb  \r\n\r\n"), "a\nb");
    assert_eq!(normalise_licence_text(b"\xef\xbb\xbfa\rb\n"), "a\nb");
    assert_eq!(normalise_licence_text(b"x \xff y\n"), "x \u{fffd} y");
}

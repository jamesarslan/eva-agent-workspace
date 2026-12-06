//! Shared fixture for the third-party notices: small `cargo metadata` and `cargo tree` outputs and
//! package folders with licence files in a temporary folder.
#![allow(dead_code)]

use std::fs;
use std::path::Path;

use serde_json::{json, Value};
use xtask::runner::{CommandOutput, CommandSpec};

pub const FIXTURE_TRIPLE: &str = "x86_64-unknown-linux-gnu";

pub const APACHE_TEXT: &str = "Demo Apache License\nVersion 2.0\n\nTERMS AND CONDITIONS FOR USE.\n";
pub const MIT_TEXT: &str = "MIT License\n\nCopyright (c) alpha authors\n\nPermission is granted.\n";

fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn id(name: &str, version: &str) -> String {
    format!("registry+https://example.com/index#{name}@{version}")
}

fn ws_id(name: &str) -> String {
    format!("path+file:///ws/{name}#0.1.0")
}

/// What `cargo tree` prints for the fixture's shipped packages: the workspace members, then the
/// third-party packages alpha 0.9.0, alpha 0.10.0, alpha 1.0.0, beta 0.2.0, delta 1.1.0,
/// epsilon 0.1.0 and gamma 2.0.0, with the extra words cargo adds after some lines.
pub const FIXTURE_TREE: &str = "\
demo-cli v0.1.0 (/ws/demo-cli)
ws-core v0.1.0 (/ws/ws-core)
delta v1.1.0
epsilon v0.1.0
alpha v1.0.0

demo-daemon v0.1.0 (/ws/demo-daemon)
alpha v0.9.0
beta v0.2.0 (proc-macro)

demo-wb v0.1.0 (/ws/demo-wb)
gamma v2.0.0
ws-core v0.1.0 (/ws/ws-core) (*)

demo-evals v0.1.0 (/ws/demo-evals)
alpha v0.10.0 (registry `example`)
";

/// Write the package folders under `root` and return the matching `cargo metadata` JSON value.
///
/// Besides the packages in [`FIXTURE_TREE`], it describes packages that are not built into the
/// shipped programs, as real `cargo metadata` output does: dev-only, dev-child, build-only,
/// tool-only and optional-only (behind a dev or build dependency, used only by a workspace tool,
/// or an optional dependency that no feature turns on).
pub fn fixture_metadata(root: &Path) -> Value {
    let reg = root.join("registry");
    let ws = root.join("ws");
    let mut packages = Vec::new();

    let mut third = |name: &str,
                     version: &str,
                     license: Value,
                     license_file: Value,
                     authors: Value,
                     repository: Value,
                     files: &[(&str, &[u8])]| {
        let dir = reg.join(format!("{name}-{version}"));
        write(&dir.join("Cargo.toml"), b"[package]\n");
        write(
            &dir.join("README.md"),
            b"Readme text that is not a licence.\n",
        );
        for (file, bytes) in files {
            write(&dir.join(file), bytes);
        }
        packages.push(json!({
            "name": name,
            "version": version,
            "id": id(name, version),
            "license": license,
            "license_file": license_file,
            "repository": repository,
            "authors": authors,
            "manifest_path": dir.join("Cargo.toml").to_string_lossy(),
            "targets": [{"name": name.replace('-', "_"), "kind": ["lib"]}],
        }));
    };

    let apache_crlf = format!("{}  \r\n\r\n", APACHE_TEXT.replace('\n', "\r\n"));
    third(
        "alpha",
        "1.0.0",
        json!("MIT OR Apache-2.0"),
        Value::Null,
        json!(["Alpha Team"]),
        json!("https://example.com/alpha"),
        &[
            ("LICENSE-MIT", MIT_TEXT.as_bytes()),
            ("LICENSE-APACHE", APACHE_TEXT.as_bytes()),
        ],
    );
    third(
        "alpha",
        "0.9.0",
        json!("MIT/Apache-2.0"),
        Value::Null,
        json!([]),
        Value::Null,
        &[("LICENSE-APACHE", apache_crlf.as_bytes())],
    );
    third(
        "alpha",
        "0.10.0",
        json!("Apache-2.0"),
        Value::Null,
        json!([]),
        Value::Null,
        &[("License.txt", APACHE_TEXT.as_bytes())],
    );
    third(
        "beta",
        "0.2.0",
        json!("Apache-2.0 AND ISC"),
        Value::Null,
        json!([]),
        json!("https://example.com/beta"),
        &[
            ("COPYING", b"Copyright \xff beta authors\n"),
            ("NOTICE", b"Beta notice text.\n"),
            ("LICENSES/ISC.txt", b"Nested licence that is not read.\n"),
        ],
    );
    third(
        "gamma",
        "2.0.0",
        json!("MIT"),
        Value::Null,
        json!(["Demo Author <demo@example.com>", "Second Author"]),
        json!("https://example.com/gamma"),
        &[],
    );
    third(
        "delta",
        "1.1.0",
        Value::Null,
        json!("legal/terms.txt"),
        json!([]),
        Value::Null,
        &[("legal/terms.txt", b"Delta terms of use.\n")],
    );
    third(
        "epsilon",
        "0.1.0",
        json!("Unlicense"),
        Value::Null,
        json!([]),
        Value::Null,
        &[("UNLICENSE", b"This is free and unencumbered software.\n")],
    );
    for name in [
        "dev-only",
        "dev-child",
        "build-only",
        "tool-only",
        "optional-only",
    ] {
        let text = format!("Licence of {name}.\n");
        third(
            name,
            "1.0.0",
            json!("MIT"),
            Value::Null,
            json!([]),
            Value::Null,
            &[("LICENSE", text.as_bytes())],
        );
    }

    let mut member = |name: &str, bins: &[&str]| {
        let dir = ws.join(name);
        write(&dir.join("Cargo.toml"), b"[package]\n");
        let mut targets: Vec<Value> = bins
            .iter()
            .map(|b| json!({"name": b, "kind": ["bin"]}))
            .collect();
        targets.push(json!({"name": name.replace('-', "_"), "kind": ["lib"]}));
        packages.push(json!({
            "name": name,
            "version": "0.1.0",
            "id": ws_id(name),
            "license": "MIT",
            "license_file": null,
            "repository": null,
            "authors": [],
            "manifest_path": dir.join("Cargo.toml").to_string_lossy(),
            "targets": targets,
        }));
    };
    member("demo-cli", &["eva"]);
    member("demo-daemon", &["eva-d"]);
    member("demo-wb", &["wb"]);
    member("demo-evals", &["eva-evals"]);
    member("ws-core", &[]);
    member("demo-xtask", &["xtask"]);

    json!({
        "packages": packages,
        "workspace_members": [
            ws_id("demo-cli"), ws_id("demo-daemon"), ws_id("demo-wb"), ws_id("demo-evals"),
            ws_id("ws-core"), ws_id("demo-xtask"),
        ],
        "version": 1,
    })
}

/// Change one field of the fixture package `name` (any version).
pub fn set_package_field(meta: &mut Value, name: &str, field: &str, value: Value) {
    for pkg in meta["packages"].as_array_mut().unwrap() {
        if pkg["name"] == name {
            pkg[field] = value.clone();
        }
    }
}

/// Answer `rustc -vV`, `cargo metadata` and `cargo tree` the way the real tools do (`cargo tree`
/// with [`FIXTURE_TREE`]); `None` for anything else.
pub fn fake_toolchain_reply(spec: &CommandSpec, metadata_json: &str) -> Option<CommandOutput> {
    let ok = |stdout: String| CommandOutput {
        status_code: 0,
        stdout,
        stderr: String::new(),
    };
    if spec.program == "rustc" {
        return Some(ok(format!(
            "rustc 1.0.0 (demo)\nbinary: rustc\nhost: {FIXTURE_TRIPLE}\nrelease: 1.0.0\n"
        )));
    }
    if spec.program == "cargo" && spec.args.first().map(String::as_str) == Some("metadata") {
        return Some(ok(metadata_json.to_string()));
    }
    if spec.program == "cargo" && spec.args.first().map(String::as_str) == Some("tree") {
        return Some(ok(FIXTURE_TREE.to_string()));
    }
    None
}

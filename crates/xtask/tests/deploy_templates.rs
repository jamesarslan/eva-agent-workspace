//! Validation tests for Docker, Cloud/VPS deploy templates, packaging manifests,
//! hosting docs, and GitHub Actions workflows.
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;

use xtask::workspace_root;

const REQUIRED_FILES: &[&str] = &[
    ".dockerignore",
    "Dockerfile",
    "docker-compose.yml",
    "deploy/docker/entrypoint.sh",
    "deploy/docker/compose.server.yml",
    "deploy/docker/server-up.sh",
    "deploy/vps/Caddyfile",
    "deploy/vps/eva-d.service",
    "deploy/vps/cloudflare-tunnel.md",
    "deploy/fly/fly.toml",
    "deploy/railway/railway.json",
    "deploy/render/render.yaml",
    "deploy/packaging/eva.rb",
    "deploy/packaging/eva.json",
    "deploy/packaging/winget-eva.yaml",
    "deploy/packaging/linux/eva.desktop",
    "deploy/packaging/linux/eva-d.service",
    "deploy/packaging/linux/check.sh",
    "deploy/packaging/windows/eva.iss",
    "deploy/packaging/windows/check.ps1",
    "docs/hosting.md",
    ".github/workflows/ci.yml",
    ".github/workflows/release.yml",
];

/// Minimal strict RFC 8259 JSON parser for validating JSON templates without adding crate deps.
struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn parse_document(input: &'a str) -> Result<(), String> {
        let mut p = Self::new(input);
        p.skip_ws();
        p.parse_value()?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(format!("trailing bytes at offset {}", p.pos));
        }
        Ok(())
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<(), String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string(),
            Some(b't') => self.expect_literal(b"true"),
            Some(b'f') => self.expect_literal(b"false"),
            Some(b'n') => self.expect_literal(b"null"),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(c) => Err(format!("unexpected byte 0x{c:02x} at offset {}", self.pos)),
            None => Err("unexpected EOF".to_string()),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid literal at offset {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<(), String> {
        self.pos += 1; // '{'
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected string key at offset {}", self.pos));
            }
            self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at offset {}", self.pos));
            }
            self.pos += 1;
            self.parse_value()?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.pos)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<(), String> {
        self.pos += 1; // '['
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.parse_value()?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.pos)),
            }
        }
    }

    fn parse_string(&mut self) -> Result<(), String> {
        self.pos += 1; // '"'
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(()),
                b'\\' => {
                    if self.pos >= self.bytes.len() {
                        return Err("unterminated escape".to_string());
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    match esc {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            if self.pos + 4 > self.bytes.len()
                                || !self.bytes[self.pos..self.pos + 4]
                                    .iter()
                                    .all(|c| c.is_ascii_hexdigit())
                            {
                                return Err(format!("invalid \\u escape at offset {}", self.pos));
                            }
                            self.pos += 4;
                        }
                        _ => return Err(format!("invalid escape at offset {}", self.pos)),
                    }
                }
                0x00..=0x1f => {
                    return Err(format!("unescaped control char at offset {}", self.pos - 1));
                }
                _ => {}
            }
        }
        Err("unterminated string".to_string())
    }

    fn parse_number(&mut self) -> Result<(), String> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at offset {}", self.pos)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("invalid fractional number at offset {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("invalid exponent at offset {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(())
    }
}

fn read_repo_file(root: &Path, rel: &str) -> String {
    let path = root.join(rel);
    assert!(path.is_file(), "expected file to exist: {}", path.display());
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    assert!(!text.trim().is_empty(), "file must not be empty: {rel}");
    text
}

#[test]
fn deploy_templates_exist_parse_and_are_clean() {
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

    for rel in REQUIRED_FILES {
        let content = read_repo_file(&root, rel);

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
    }

    // Parse TOML: deploy/fly/fly.toml
    let fly_text = read_repo_file(&root, "deploy/fly/fly.toml");
    let fly_val: toml::Value =
        toml::from_str(&fly_text).expect("deploy/fly/fly.toml must be valid TOML");
    assert_eq!(
        fly_val["http_service"]["internal_port"].as_integer(),
        Some(4310),
        "fly.toml internal_port must be 4310"
    );
    assert_eq!(
        fly_val["mounts"]["destination"].as_str(),
        Some("/data"),
        "fly.toml mounts.destination must be /data"
    );
    assert!(
        fly_text.contains("/api/health"),
        "fly.toml must check /api/health"
    );

    // Parse JSON: deploy/railway/railway.json and deploy/packaging/eva.json
    let railway_text = read_repo_file(&root, "deploy/railway/railway.json");
    JsonParser::parse_document(&railway_text)
        .expect("deploy/railway/railway.json must be valid JSON");
    assert!(
        railway_text.contains("/api/health"),
        "railway.json must reference /api/health"
    );
    assert!(
        railway_text.contains("DOCKERFILE"),
        "railway.json must use DOCKERFILE builder"
    );

    let scoop_text = read_repo_file(&root, "deploy/packaging/eva.json");
    JsonParser::parse_document(&scoop_text).expect("deploy/packaging/eva.json must be valid JSON");
    assert!(scoop_text.contains("eva.exe") && scoop_text.contains("eva-d.exe"));

    // Verify port 4310 and /api/health across core hosting templates & docs
    for rel in [
        "Dockerfile",
        "docker-compose.yml",
        "deploy/vps/Caddyfile",
        "deploy/fly/fly.toml",
        "deploy/render/render.yaml",
        "docs/hosting.md",
    ] {
        let text = read_repo_file(&root, rel);
        assert!(text.contains("4310"), "{rel} must reference port 4310");
        assert!(
            text.contains("/api/health"),
            "{rel} must reference /api/health"
        );
    }

    // Verify Caddyfile SSE flush and entrypoint safety
    let caddy = read_repo_file(&root, "deploy/vps/Caddyfile");
    assert!(caddy.contains("flush_interval -1"));

    let entrypoint = read_repo_file(&root, "deploy/docker/entrypoint.sh");
    // A new eva.toml gets the port in EVA_PORT, or 4310 when it is not set.
    assert!(entrypoint.contains("0.0.0.0:${EVA_PORT:-4310}"));
    assert!(entrypoint.contains("EVA_API_BEARER_TOKEN"));
    assert!(!entrypoint.contains("echo \"$token\""));
    assert!(!entrypoint.contains("echo $token"));

    // Verify CI and Release workflows
    let ci = read_repo_file(&root, ".github/workflows/ci.yml");
    for needle in [
        "ubuntu-latest",
        "macos-latest",
        "windows-latest",
        "cargo build --workspace --locked",
        "cargo test --workspace --locked",
        "scan .",
    ] {
        assert!(ci.contains(needle), "ci.yml missing `{needle}`");
    }

    for needle in ["cargo run -p xtask --locked -- dist", "dist --check"] {
        assert!(ci.contains(needle), "ci.yml missing `{needle}`");
    }

    let release = read_repo_file(&root, ".github/workflows/release.yml");
    for needle in [
        "xtask",
        "dist --check",
        "SHA256SUMS",
        "CHANGELOG.md",
        ".github/release-install-notes.md",
        "linux/amd64",
        "linux/arm64",
        "ubuntu-24.04-arm",
        "push-by-digest=true",
        "docker buildx imagetools create",
        "ghcr.io/${{ github.repository }}",
    ] {
        assert!(release.contains(needle), "release.yml missing `{needle}`");
    }
    // The arm64 image is built on an arm64 runner, not emulated.
    assert!(
        !release.contains("setup-qemu-action"),
        "release.yml must not build the image under QEMU"
    );
    read_repo_file(&root, ".github/release-install-notes.md");

    // Every checkout leaves no token behind, and the default token is read-only.
    for (rel, text) in [
        (".github/workflows/ci.yml", &ci),
        (".github/workflows/release.yml", &release),
    ] {
        // A Windows checkout may hold CRLF line endings.
        assert!(
            text.replace("\r\n", "\n")
                .contains("permissions:\n  contents: read"),
            "{rel} must default to `permissions: contents: read`"
        );
        assert_eq!(
            text.matches("uses: actions/checkout@").count(),
            text.matches("persist-credentials: false").count(),
            "{rel}: every checkout must set `persist-credentials: false`"
        );
    }

    // Verify docs/README.md links to hosting.md
    let docs_readme = read_repo_file(&root, "docs/README.md");
    assert!(
        docs_readme.contains("(hosting.md)"),
        "docs/README.md must link to hosting.md"
    );
}

/// The lines of a YAML or shell file that are not comments.
fn code_lines(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect()
}

#[test]
fn docker_port_follows_eva_port() {
    let root = workspace_root().expect("workspace_root");

    // The image's health check asks the port in EVA_PORT, in shell form so the container's own
    // environment decides.
    let dockerfile = read_repo_file(&root, "Dockerfile");
    assert!(
        dockerfile.contains(r#"CMD curl -fsS "http://127.0.0.1:${EVA_PORT:-4310}/api/health""#),
        "the Dockerfile health check must follow EVA_PORT"
    );

    // Compose: the published port, the variable handed to the container, the health check and
    // the address Caddy forwards to all follow EVA_PORT and fall back to 4310.
    let compose = read_repo_file(&root, "docker-compose.yml");
    for needle in [
        r#""127.0.0.1:${EVA_PORT:-4310}:${EVA_PORT:-4310}""#,
        r#"EVA_PORT: "${EVA_PORT:-}""#,
        "http://127.0.0.1:$${EVA_PORT:-4310}/api/health",
        r#"EVA_UPSTREAM: "eva:${EVA_PORT:-4310}""#,
    ] {
        assert!(
            compose.contains(needle),
            "docker-compose.yml missing `{needle}`"
        );
    }

    // The entrypoint checks the port, has a sign-in token before it changes the port in an
    // existing eva.toml, and never starts Eva when that change failed.
    let entrypoint = read_repo_file(&root, "deploy/docker/entrypoint.sh");
    let token_at = entrypoint
        .find(r#"printf 'EVA_API_BEARER_TOKEN=%s\n'"#)
        .expect("entrypoint.sh writes the sign-in token");
    let port_at = entrypoint
        .find(r#"eva serve lan --port "$EVA_PORT" --apply"#)
        .expect("entrypoint.sh writes EVA_PORT with `eva serve lan`");
    let start_at = entrypoint
        .find("exec eva-d")
        .expect("entrypoint.sh starts eva-d");
    assert!(
        token_at < port_at && port_at < start_at,
        "entrypoint.sh order must be: token, port, start"
    );
    assert!(entrypoint.contains("EVA_PORT must be a number from 1 to 65535"));
    // Railway and Render set PORT for their own routing; Eva does not follow it.
    assert!(
        !entrypoint.contains("$PORT") && !entrypoint.contains("${PORT"),
        "entrypoint.sh must not read PORT"
    );
}

#[test]
fn docker_server_mode_keeps_its_promises() {
    let root = workspace_root().expect("workspace_root");

    let compose = read_repo_file(&root, "deploy/docker/compose.server.yml");
    let lines = code_lines(&compose);
    let has = |needle: &str| lines.iter().any(|line| line.contains(needle));

    assert!(has("name: eva-server"), "a project of its own");
    assert!(has("network_mode: host"), "the server's own network");
    assert!(
        !lines
            .iter()
            .any(|line| line.trim_start().starts_with("ports:")),
        "compose.server.yml must publish no ports: Eva binds the port herself"
    );
    assert!(
        compose.lines().any(|l| l.trim() == "pid: host"),
        "compose.server.yml must share the server's process list, or wb marks runs started outside the container as stopped"
    );
    assert!(
        has("${EVA_UID:?") && has("${EVA_GID:?"),
        "the user must come from EVA_UID and EVA_GID, and both must be required"
    );
    let user_line = lines
        .iter()
        .find(|line| line.trim_start().starts_with("user:"))
        .expect("compose.server.yml sets `user:`");
    assert!(user_line.contains("${EVA_UID:?") && user_line.contains("${EVA_GID:?"));
    assert!(has("- /etc/passwd:/etc/passwd:ro"));
    assert!(has("- /etc/group:/etc/group:ro"));
    assert!(has(r#"- "${HOME}:${HOME}""#), "the home folder, same path");
    assert!(has("${EVA_DATA_DIR:?"), "the data folder must be required");
    assert!(has("label=disable"));
    // No mount is relabelled: z or Z on a home folder rewrites the label of every file in it.
    for line in lines.iter().filter(|l| l.trim_start().starts_with("- ")) {
        let mount = line.trim().trim_start_matches("- ").trim_matches('"');
        assert!(
            !mount.ends_with(":z")
                && !mount.ends_with(":Z")
                && !mount.contains(":z,")
                && !mount.contains(":Z,")
                && !mount.contains(",z")
                && !mount.contains(",Z"),
            "compose.server.yml must not relabel a mount: {line}"
        );
    }
    assert!(has(
        r#"PATH: "/usr/local/bin:/usr/bin:/bin:${HOME}/.local/bin""#
    ));
    assert!(has(r#"EVA_PORT: "${EVA_PORT:-4310}""#));
    assert!(has("http://127.0.0.1:$${EVA_PORT:-4310}/api/health"));

    let script = read_repo_file(&root, "deploy/docker/server-up.sh");
    assert!(script.starts_with("#!/usr/bin/env bash"));
    assert!(script.contains("set -euo pipefail"));
    assert!(script.contains("compose.server.yml"));
    assert!(script.contains("--dry-run"));
    // It refuses root before it does anything else with Docker or the disk.
    let root_check_at = script
        .find(r#"if [ "$(id -u)" -eq 0 ]; then"#)
        .expect("server-up.sh refuses to run as root");
    assert!(script.contains("Do not run this as root or with sudo."));
    // The data folder is made, for the user only, before the container starts.
    let mkdir_at = script
        .find(r#"mkdir -p "$EVA_DATA_DIR""#)
        .expect("server-up.sh creates the data folder");
    let chmod_at = script
        .find(r#"chmod 700 "$EVA_DATA_DIR""#)
        .expect("server-up.sh makes the data folder private");
    let up_at = script
        .find(r#""${UP_CMD[@]}""#)
        .expect("server-up.sh runs the compose command");
    assert!(script.contains(r#"UP_CMD=(docker compose -f "$COMPOSE_FILE_PATH" up -d)"#));
    assert!(
        root_check_at < mkdir_at && mkdir_at < chmod_at && chmod_at < up_at,
        "server-up.sh order must be: refuse root, create the data folder, start"
    );
    assert!(script.contains("EVA_UID=\"$(id -u)\"") && script.contains("EVA_GID=\"$(id -g)\""));
    // It only names commands that exist: the token is read from the file the entrypoint writes.
    assert!(
        script.contains("eva connect") && !script.contains("secrets.env"),
        "server-up.sh ends with a one-time link (`eva connect`), not by printing the token"
    );
}

#[test]
fn third_party_actions_are_pinned_to_a_full_commit() {
    let root = workspace_root().expect("workspace_root");
    let mut checked = 0usize;
    for rel in [
        ".github/workflows/ci.yml",
        ".github/workflows/release.yml",
        ".github/workflows/pages.yml",
    ] {
        let text = read_repo_file(&root, rel);
        for line in text.lines() {
            let trimmed = line.trim_start().trim_start_matches("- ");
            let Some(rest) = trimmed.strip_prefix("uses:") else {
                continue;
            };
            let spec = rest.split_whitespace().next().unwrap_or("");
            if spec.starts_with("actions/") || spec.starts_with("github/") || spec.starts_with("./")
            {
                continue;
            }
            let (_, reference) = spec
                .split_once('@')
                .unwrap_or_else(|| panic!("{rel}: `{spec}` names no version"));
            assert!(
                reference.len() == 40 && reference.chars().all(|c| c.is_ascii_hexdigit()),
                "{rel}: third-party action `{spec}` must be pinned to a full commit SHA"
            );
            assert!(
                line.contains(" # "),
                "{rel}: pinned action `{spec}` needs its version in a comment"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no third-party actions were found to check");
}

/// The installer, the tray and the notifications name the same things to Windows.
#[test]
fn the_windows_installer_agrees_with_the_programs() {
    let root = workspace_root().expect("workspace root");
    let installer = read_repo_file(&root, "deploy/packaging/windows/eva.iss").replace("\r\n", "\n");
    let programs = read_repo_file(&root, "crates/eva-setup/src/windows_app.rs");
    let notice = read_repo_file(&root, "crates/eva-notify/src/windows.rs");

    let id = "Eva.Workspace";
    assert!(programs.contains(&format!("APP_ID: &str = \"{id}\"")));
    assert!(notice.contains(&format!("$id='{id}'")));
    assert!(installer.contains(&format!("AppUserModelID: \"{id}\"")));
    for key in [r"Software\Classes\AppUserModelId\Eva.Workspace", r"Software\Classes\eva\shell\open\command", r"Software\Microsoft\Windows\CurrentVersion\Run"] {
        assert!(programs.contains(key) && installer.contains(&format!("Subkey: \"{key}\"")), "{key}");
    }
    // The page is the last word, and Eva starts without a window at sign-in, as in `windows_app`.
    for command in [r#"\eva-tray.exe"" --page ""%1""""#, r#"\eva-tray.exe"" --no-open""#] {
        assert!(installer.contains(command), "{command}");
    }

    // For this person only, without an administrator, and all the programs of a bundle.
    assert!(installer.contains("\nPrivilegesRequired=lowest\n") && !installer.contains("HKLM"));
    assert!(installer.contains(r"DefaultDirName={localappdata}\Programs\Eva"));
    for program in xtask::runner::shipped_bins_for_os("windows") {
        assert!(installer.contains(&format!("\\bin\\{program}.exe\"; DestDir: \"{{app}}\"")), "{program}");
    }
    let icon = fs::read(root.join("brand/png/eva.ico")).expect("read eva.ico");
    assert_eq!(&icon[..4], [0, 0, 1, 0]);
}

#[test]
fn the_release_builds_checks_and_publishes_every_installer() {
    let root = workspace_root().expect("workspace root");
    let release = read_repo_file(&root, ".github/workflows/release.yml");
    for needle in [
        "linux-packages target/dist/",
        "deploy/packaging/linux/check.sh",
        "deploy/packaging/windows/eva.iss",
        "deploy/packaging/windows/check.ps1",
        "mac-app target/release target/dist",
    ] {
        assert!(release.contains(needle), "release.yml missing `{needle}`");
    }
    let publish = release.split("gh release create").nth(1).expect("a publishing step");
    let publish = publish.lines().find(|line| line.trim_end().ends_with("SHA256SUMS")).expect("the list of files");
    for kind in ["Eva-*.exe", "Eva-*.dmg", "eva_*.deb", "eva-*.rpm", "eva-*.tar.gz", "eva-*.zip"] {
        assert!(publish.split_whitespace().any(|word| word == kind), "{kind} is not published");
        assert!(release.contains(&format!("target/dist/{kind}")) && release.contains(&format!("dist-all/{kind}")), "{kind}");
    }
    // A secret reaches a step through its environment and never a command line.
    for line in release.lines().filter(|line| line.contains("secrets.EVA_")) {
        let (name, value) = line.trim().split_once(": ").expect("NAME: ${{ secrets.X }}");
        assert!(name.chars().all(|c| c.is_ascii_uppercase() || c == '_') && value.starts_with("${{ secrets."), "{line}");
    }
}

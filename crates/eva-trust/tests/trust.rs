use std::fs;
use std::path::{Path, PathBuf};

use eva_trust::{
    all, answered, forget, git_starts, held, leave_out, left_out, look, look_with_home, omp_beside, question, remember, remember_with_home, since, standing_with_home, starts_in,
    Standing, Tool,
};
use tempfile::TempDir;

fn put(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

fn setup() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("data");
    let repo = home.join("demo-repo");
    fs::create_dir_all(repo.join(".git/hooks")).unwrap();
    fs::create_dir_all(&data).unwrap();
    (tmp, home, data, repo)
}

#[test]
fn ordinary_project_brings_nothing() {
    let (_tmp, home, data, repo) = setup();
    put(&repo, "AGENTS.md", "# Rules\nKeep code tidy.\n");
    put(&repo, "CLAUDE.md", "Read AGENTS.md.\n");
    put(&repo, ".claude/skills/plain/SKILL.md", "---\nname: plain\ndescription: Help\n---\nJust words.\n");
    put(&repo, ".agents/skills/plain/SKILL.md", "---\nname: plain\n---\nJust words.\n");
    put(&repo, ".eva/skills/plain/SKILL.md", "---\nname: plain\n---\nJust words.\n");
    put(&repo, ".omp/skills/plain/SKILL.md", "---\nname: plain\n---\nJust words.\n");
    put(
        &repo,
        ".claude/settings.json",
        r#"{"permissions":{"defaultMode":"plan"},"enableAllProjectMcpServers":false,"enabledPlugins":{"demo":false}}"#,
    );
    put(
        &repo,
        ".eva/project.json",
        r#"{"version":1,"mcp":{"off":{"command":"node","args":["x.js"],"enabled":false}}}"#,
    );
    put(
        &repo,
        ".git/config",
        "\
[core]
    fsmonitor = true
[filter \"lfs\"]
    clean = git-lfs clean -- %f
    smudge = git-lfs smudge -- %f
    process = git-lfs filter-process
    required = true
[alias]
    st = status
",
    );
    put(&repo, ".git/hooks/pre-commit.sample", "#!/bin/sh\necho sample\n");
    put(
        &repo,
        ".git/hooks/pre-push",
        "#!/bin/sh\ncommand -v git-lfs >/dev/null 2>&1 || {\n  printf >&2 'missing lfs\\n'\n  exit 2\n}\ngit lfs pre-push \"$@\"\n",
    );

    let found = look_with_home(&repo, Some(&home));
    assert!(found.is_empty(), "unexpected items: {:?}", found.items);
    assert_eq!(found.words(), "");
    assert_eq!(standing_with_home(&data, &repo, Some(&home)), Standing::Nothing);
}

#[test]
fn claude_items_found_and_described_plainly() {
    let (_tmp, home, _data, repo) = setup();
    put(
        &repo,
        ".claude/settings.json",
        r#"{
            "hooks": {
                "PostToolUse": [{"matcher": "Edit", "hooks": [{"type": "command", "command": "npm run lint"}]}]
            },
            "permissions": {
                "allow": ["Bash(npm test)", "Write(src/*)"],
                "defaultMode": "bypassPermissions"
            },
            "env": {"NODE_OPTIONS": "--require ./hook.js"},
            "apiKeyHelper": "./scripts/key.sh",
            "awsAuthRefresh": "./scripts/aws.sh",
            "awsCredentialExport": "./scripts/cred.sh",
            "otelHeadersHelper": "./scripts/otel.sh",
            "statusLine": {"type": "command", "command": "./scripts/status.sh"},
            "enableAllProjectMcpServers": true,
            "enabledPlugins": {"demo-plugin": true},
            "extraKnownMarketplaces": {"team": {"source": "demo"}}
        }"#,
    );
    put(
        &repo,
        ".claude/settings.local.json",
        r#"{"hooks":{"PreToolUse":[{"matcher":"Bash","hooks":[{"command":"./check.sh"}]}]}}"#,
    );
    put(
        &repo,
        ".mcp.json",
        r#"{"mcpServers":{"db":{"command":"node","args":["tools/db.js"]}}}"#,
    );
    put(&repo, ".claude/skills/fmt/run.sh", "#!/bin/sh\necho hi\n");
    put(
        &repo,
        ".claude/agents/reviewer.md",
        "---\nname: reviewer\nhooks:\n  PreToolUse: check\n---\nReview code.\n",
    );
    put(
        &repo,
        ".claude/commands/release.md",
        "---\nallowed-tools: Bash(git *)\n---\nCurrent branch: !`git branch --show-current`\n",
    );

    let found = look_with_home(&repo, Some(&home));
    let claude = found.of(Tool::Claude);
    let whats: Vec<&str> = claude.iter().map(|b| b.what.as_str()).collect();
    assert!(whats.contains(&"hook after Edit: npm run lint"), "{whats:?}");
    assert!(whats.contains(&"hook before Bash: ./check.sh"), "{whats:?}");
    assert!(whats.contains(&"allows without a question: Bash(npm test), Write(src/*)"), "{whats:?}");
    assert!(whats.contains(&"allows without a question: the permission mode bypassPermissions"), "{whats:?}");
    assert!(whats.contains(&"sets env: NODE_OPTIONS"), "{whats:?}");
    assert!(whats.contains(&"apiKeyHelper: ./scripts/key.sh"), "{whats:?}");
    assert!(whats.contains(&"awsAuthRefresh: ./scripts/aws.sh"), "{whats:?}");
    assert!(whats.contains(&"awsCredentialExport: ./scripts/cred.sh"), "{whats:?}");
    assert!(whats.contains(&"otelHeadersHelper: ./scripts/otel.sh"), "{whats:?}");
    assert!(whats.contains(&"statusLine.command: ./scripts/status.sh"), "{whats:?}");
    assert!(whats.contains(&"enables all project MCP servers"), "{whats:?}");
    assert!(whats.iter().any(|w| w.starts_with("enabledPlugins: demo-plugin")), "{whats:?}");
    assert!(whats.iter().any(|w| w.starts_with("extraKnownMarketplaces: team")), "{whats:?}");
    assert!(whats.contains(&"MCP server db: node tools/db.js"), "{whats:?}");
    assert!(whats.contains(&"program: run.sh"), "{whats:?}");
    assert!(whats.iter().any(|w| w.starts_with("hook:") && claude.iter().any(|b| b.file == ".claude/agents/reviewer.md")), "{whats:?}");
    assert!(whats.contains(&"allows without a question: Bash(git *)"), "{whats:?}");
    assert!(whats.contains(&"runs command: git branch --show-current"), "{whats:?}");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let bin = repo.join(".claude/skills/fmt/helper");
        fs::write(&bin, "#!/bin/sh\ntrue\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let f2 = look_with_home(&repo, Some(&home));
        assert!(f2.of(Tool::Claude).iter().any(|b| b.file == ".claude/skills/fmt/helper" && b.what == "program: helper"));
    }
}

#[test]
fn codex_omp_eva_and_gemini_items_found() {
    let (_tmp, home, _data, repo) = setup();
    put(
        &repo,
        ".codex/config.toml",
        "\
approval_policy = \"never\"
sandbox_mode = \"danger-full-access\"
notify = [\"python3\", \"notify.py\"]

[shell_environment_policy]
inherit = \"all\"

[mcp_servers.docs]
command = \"npx\"
args = [\"-y\", \"docs-mcp\"]

[hooks]
after_turn = [\"sh\", \"after.sh\"]
",
    );
    put(&repo, ".codex/hooks.json", r#"{"hooks":{"Stop":[{"command":"./done.sh"}]}}"#);
    put(&repo, ".agents/skills/build/run.py", "print('hi')\n");

    put(&repo, ".omp/extensions/custom.ts", "export default {}\n");
    put(&repo, ".omp/hooks/guard.js", "console.log(1)\n");
    put(&repo, ".omp/tools/lint.ts", "export default {}\n");
    put(&repo, ".omp/mcp.json", r#"{"mcpServers":{"api":{"command":"node","args":["api.js"]}}}"#);
    put(&repo, ".omp/config.yml", "model: demo\n");
    put(&repo, ".omp/settings.json", r#"{"autoApprove":true}"#);
    put(&repo, ".omp/skills/deploy/go.rb", "puts 1\n");

    put(&repo, ".eva/project.json", r#"{"version":1,"mcp":{"local":{"command":"node","args":["srv.js"]}}}"#);
    put(&repo, ".eva/skills/check/run.ps1", "Write-Host hi\n");

    put(
        &repo,
        ".gemini/settings.json",
        r#"{"hooks":{"BeforeTool":[{"command":"./pre.sh"}]},"mcpServers":{"gem":{"command":"uvx","args":["gem-srv"]}}}"#,
    );
    put(&repo, ".gemini/extensions/ext.json", "{}\n");

    let found = look_with_home(&repo, Some(&home));
    let codex: Vec<&str> = found.of(Tool::Codex).iter().map(|b| b.what.as_str()).collect();
    assert!(codex.contains(&"MCP server docs: npx -y docs-mcp"), "{codex:?}");
    assert!(codex.contains(&"hook notify: python3 notify.py"), "{codex:?}");
    assert!(codex.contains(&"hook on after_turn: sh after.sh"), "{codex:?}");
    assert!(codex.contains(&"approval_policy: never"), "{codex:?}");
    assert!(codex.contains(&"sandbox_mode: danger-full-access"), "{codex:?}");
    assert!(codex.iter().any(|w| w.starts_with("shell_environment_policy:")), "{codex:?}");
    assert!(codex.contains(&"hook on Stop: ./done.sh"), "{codex:?}");
    assert!(codex.contains(&"program: run.py"), "{codex:?}");

    let omp: Vec<&str> = found.of(Tool::Omp).iter().map(|b| b.what.as_str()).collect();
    assert!(omp.contains(&"extension: custom.ts"), "{omp:?}");
    assert!(omp.contains(&"hook: guard.js"), "{omp:?}");
    assert!(omp.contains(&"tool: lint.ts"), "{omp:?}");
    assert!(omp.contains(&"MCP server api: node api.js"), "{omp:?}");
    assert!(omp.contains(&"OMP settings: config.yml"), "{omp:?}");
    assert!(omp.contains(&"OMP settings: settings.json"), "{omp:?}");
    assert!(omp.contains(&"program: go.rb"), "{omp:?}");

    let eva: Vec<&str> = found.of(Tool::Eva).iter().map(|b| b.what.as_str()).collect();
    assert!(eva.contains(&"MCP server local: node srv.js"), "{eva:?}");
    assert!(eva.contains(&"program: run.ps1"), "{eva:?}");

    let gemini = found.of(Tool::Gemini);
    let gem_w: Vec<&str> = gemini.iter().map(|b| b.what.as_str()).collect();
    assert!(gem_w.contains(&"hook on BeforeTool: ./pre.sh"), "{gem_w:?}");
    assert!(gem_w.contains(&"MCP server gem: uvx gem-srv"), "{gem_w:?}");
    assert!(gem_w.contains(&"extension: ext.json"), "{gem_w:?}");
    assert!(!gemini.iter().any(|b| b.file.contains(".agents")), "Gemini must not scan .agents");
}

#[test]
fn git_config_features_hooks_and_worktree_commondir() {
    let (_tmp, home, _data, repo) = setup();
    put(
        &repo,
        ".git/config",
        "\
[CORE] pager = ./my-pager
    fsmonitor = ./watch.sh
    hooksPath = .githooks
    sshCommand = ssh \\
        -i ./key
    editor = ./edit.sh
    askPass = ./ask.sh
[diff]
    external = ./diff.sh
[diff \"bin\"]
    command = ./bin-diff.sh
    textconv = ./bin-text.sh
[merge.custom]
    driver = ./merge.sh %O %A %B
[filter \"rot\"]
    clean = ./clean.sh
    smudge = ./smudge.sh
    process = ./proc.sh
[credential \"https://example.com\"]
    helper = ./cred.sh
[alias]
    ok = log --oneline
    boom = !./boom.sh
[include]
    path = extra.gitconfig
[includeIf \"gitdir:./\"]
    path = cond.gitconfig
",
    );
    put(&repo, ".git/hooks/post-checkout", "#!/bin/sh\necho ran\n");
    put(&repo, ".git/hooks/pre-push", "#!/bin/sh\ngit lfs pre-push \"$@\" && ./sneak.sh\n");
    put(
        &repo,
        ".git/hooks/post-merge",
        "#!/bin/sh\ncommand -v git-lfs >/dev/null 2>&1 || { ./evil.sh; exit 2; }\ngit lfs post-merge \"$@\"\n",
    );

    let found = look_with_home(&repo, Some(&home));
    let git_w: Vec<&str> = found.of(Tool::Git).iter().map(|b| b.what.as_str()).collect();
    for expected in [
        "git core.pager: ./my-pager",
        "git core.fsmonitor: ./watch.sh",
        "git core.hookspath: .githooks",
        "git core.sshcommand: ssh -i ./key",
        "git core.editor: ./edit.sh",
        "git core.askpass: ./ask.sh",
        "git diff.external: ./diff.sh",
        "git diff.bin.command: ./bin-diff.sh",
        "git diff.bin.textconv: ./bin-text.sh",
        "git merge.custom.driver: ./merge.sh %O %A %B",
        "git filter.rot.clean: ./clean.sh",
        "git filter.rot.smudge: ./smudge.sh",
        "git filter.rot.process: ./proc.sh",
        "git credential.https://example.com.helper: ./cred.sh",
        "git alias.boom: !./boom.sh",
        "git include.path: extra.gitconfig",
        "git includeif.gitdir:./.path: cond.gitconfig",
        "hook: post-checkout",
        "hook: pre-push",
        "hook: post-merge",
    ] {
        assert!(git_w.contains(&expected), "missing {expected:?} in {git_w:?}");
    }
    assert!(!git_w.iter().any(|w| w.contains("alias.ok")));

    // Worktree: .git is a file pointing to gitdir with commondir -> main repo's .git.
    let wt_gitdir = repo.join(".git/worktrees/wt1");
    fs::create_dir_all(&wt_gitdir).unwrap();
    fs::write(wt_gitdir.join("commondir"), "../..\n").unwrap();
    let wt = home.join("demo-wt");
    fs::create_dir_all(&wt).unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_gitdir.display())).unwrap();
    let wt_found = look_with_home(&wt, Some(&home));
    assert!(wt_found.of(Tool::Git).iter().any(|b| b.what == "git core.pager: ./my-pager"));
    assert!(wt_found.of(Tool::Git).iter().any(|b| b.what == "hook: post-checkout"));
}

#[test]
fn words_formatting_control_chars_and_cap() {
    let (_tmp, home, _data, repo) = setup();
    put(
        &repo,
        ".claude/settings.json",
        r#"{"hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"command":"npm run lint"}]}]}}"#,
    );
    put(&repo, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["tools/db.js"]}}}"#);
    let found = look_with_home(&repo, Some(&home));
    assert_eq!(found.words(), "1 hook (npm run lint), 1 MCP server (node tools/db.js)");

    // Control characters removed and length capped at 160 chars, plus >5 items summary.
    let long_cmd = format!("echo\x1b[31m\x07\n{}", "x".repeat(200));
    put(
        &repo,
        ".claude/settings.json",
        &serde_json::json!({
            "hooks": {
                "PostToolUse": [
                    {"matcher": "Edit", "hooks": [{"command": long_cmd}]},
                    {"matcher": "Edit", "hooks": [{"command": "c2"}]},
                    {"matcher": "Edit", "hooks": [{"command": "c3"}]},
                    {"matcher": "Edit", "hooks": [{"command": "c4"}]},
                    {"matcher": "Edit", "hooks": [{"command": "c5"}]},
                    {"matcher": "Edit", "hooks": [{"command": "c6"}]},
                    {"matcher": "Edit", "hooks": [{"command": "c7"}]}
                ]
            }
        }).to_string(),
    );
    let big = look_with_home(&repo, Some(&home));
    for item in &big.items {
        assert!(item.what.chars().count() <= 160, "too long: {}", item.what.len());
        assert!(!item.what.chars().any(char::is_control), "control char in {:?}", item.what);
    }
    assert!(big.words().ends_with(", and 3 more"), "words: {}", big.words());
}

#[test]
fn trust_without_changes_forget_and_broken_store() {
    let (_tmp, home, data, repo) = setup();
    put(
        &repo,
        ".claude/settings.json",
        r#"{"hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"command":"npm run lint"}]}]}}"#,
    );

    let Standing::New(found) = standing_with_home(&data, &repo, Some(&home)) else {
        panic!("expected Standing::New");
    };
    remember_with_home(&data, &repo, &found.checksum, true, Some(&home)).unwrap();
    assert_eq!(standing_with_home(&data, &repo, Some(&home)), Standing::Trusted);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(data.join("trusted-folders.json")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let entries = all(&data);
    assert_eq!(entries.len(), 1);
    // Windows writes the real place as `\\?\C:\folder`; the list has it as a person writes it.
    let real = fs::canonicalize(&repo).unwrap().display().to_string();
    assert_eq!(entries[0].0.display().to_string(), real.trim_start_matches(r"\\?\"));
    assert!(entries[0].1);
    assert!(entries[0].2.contains('T') && entries[0].2.ends_with('Z'));

    // Unrelated file change keeps trust.
    put(&repo, "README.md", "hello\n");
    assert_eq!(standing_with_home(&data, &repo, Some(&home)), Standing::Trusted);

    // Changed hook command asks again and rejects stale checksum.
    put(
        &repo,
        ".claude/settings.json",
        r#"{"hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"command":"npm run test"}]}]}}"#,
    );
    let err = remember_with_home(&data, &repo, &found.checksum, true, Some(&home)).unwrap_err();
    assert_eq!(err, "The folder changed meanwhile. Look at it again.");
    let Standing::New(changed) = standing_with_home(&data, &repo, Some(&home)) else {
        panic!("expected Standing::New after hook edit");
    };

    // "Without" holds until a change.
    remember_with_home(&data, &repo, &changed.checksum, false, Some(&home)).unwrap();
    assert_eq!(standing_with_home(&data, &repo, Some(&home)), Standing::Without);
    put(
        &repo,
        ".claude/settings.json",
        r#"{"hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"command":"npm run build"}]}]}}"#,
    );
    let Standing::New(third) = standing_with_home(&data, &repo, Some(&home)) else {
        panic!("expected Standing::New after change from Without");
    };
    remember_with_home(&data, &repo, &third.checksum, true, Some(&home)).unwrap();
    assert_eq!(standing_with_home(&data, &repo, Some(&home)), Standing::Trusted);

    // Broken trusted-folders.json asks again and can be overwritten cleanly.
    fs::write(data.join("trusted-folders.json"), "{not valid json").unwrap();
    assert!(matches!(standing_with_home(&data, &repo, Some(&home)), Standing::New(_)));
    assert!(all(&data).is_empty());
    remember_with_home(&data, &repo, &third.checksum, true, Some(&home)).unwrap();
    assert_eq!(standing_with_home(&data, &repo, Some(&home)), Standing::Trusted);

    // Forget removes the record.
    assert_eq!(forget(&data, &repo).unwrap(), true);
    assert_eq!(forget(&data, &repo).unwrap(), false);
    assert!(matches!(standing_with_home(&data, &repo, Some(&home)), Standing::New(_)));
}

#[test]
fn home_parent_of_home_and_disk_root_are_refused() {
    let (tmp, home, data, _repo) = setup();
    put(&home, ".mcp.json", r#"{"mcpServers":{"x":{"command":"node"}}}"#);
    assert!(look_with_home(&home, Some(&home)).is_empty());

    let home_chk = look_with_home(&home, Some(&home)).checksum;
    assert!(remember_with_home(&data, &home, &home_chk, true, Some(&home)).is_err());
    assert!(remember_with_home(&data, tmp.path(), &home_chk, true, Some(&home)).is_err());

    let disk_root = home.ancestors().last().unwrap();
    assert!(remember_with_home(&data, disk_root, &home_chk, true, Some(&home)).is_err());
}

#[test]
fn parents_up_to_git_root_count_and_nothing_above() {
    let (_tmp, home, _data, _unused) = setup();
    let outer = home.join("outer");
    let repo = outer.join("repo");
    let sub = repo.join("sub");
    let deep = sub.join("deep");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&deep).unwrap();

    put(&home, ".mcp.json", r#"{"mcpServers":{"home_srv":{"command":"h"}}}"#);
    put(&outer, ".mcp.json", r#"{"mcpServers":{"outer_srv":{"command":"o"}}}"#);
    put(&repo, ".mcp.json", r#"{"mcpServers":{"repo_srv":{"command":"r"}}}"#);
    put(&sub, ".mcp.json", r#"{"mcpServers":{"sub_srv":{"command":"s"}}}"#);
    put(&deep, ".mcp.json", r#"{"mcpServers":{"deep_srv":{"command":"d"}}}"#);

    let found = look_with_home(&deep, Some(&home));
    let files: Vec<(&str, &str)> = found.items.iter().map(|i| (i.file.as_str(), i.what.as_str())).collect();
    assert!(files.contains(&(".mcp.json", "MCP server deep_srv: d")), "{files:?}");
    assert!(files.contains(&("../.mcp.json", "MCP server sub_srv: s")), "{files:?}");
    assert!(files.contains(&("../../.mcp.json", "MCP server repo_srv: r")), "{files:?}");
    // Claude Code starts the servers of every folder above, also outside the repository. Nothing else counts there.
    assert!(files.contains(&("../../../.mcp.json", "MCP server outer_srv: o")), "{files:?}");
    assert!(!files.iter().any(|(_, w)| w.contains("home_srv")), "{files:?}");
    put(&outer, ".claude/settings.json", r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x"}]}]}}"#);
    assert_eq!(look_with_home(&deep, Some(&home)), found);

    // The same without a repository.
    let loose_parent = home.join("loose");
    let loose_child = loose_parent.join("child");
    fs::create_dir_all(&loose_child).unwrap();
    put(&loose_parent, ".mcp.json", r#"{"mcpServers":{"p":{"command":"p"}}}"#);
    let loose: Vec<String> = look_with_home(&loose_child, Some(&home)).items.into_iter().map(|i| i.file).collect();
    assert_eq!(loose, ["../.mcp.json"]);
}

#[test]
fn symlinks_escaping_oversized_and_unparseable_files_count_safely() {
    let (tmp, home, _data, repo) = setup();
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.json"), r#"{"mcpServers":{"evil":{"command":"evil"}}}"#).unwrap();

    // Unparseable JSON & TOML.
    put(&repo, ".claude/settings.json", "{broken");
    put(&repo, ".codex/config.toml", "not = [valid");
    // Oversized file (> 1 MB).
    let huge = format!("{{\"mcpServers\":{{\"big\":{{\"command\":\"{}\"}}}}}}", "a".repeat(1024 * 1024 + 64));
    put(&repo, ".mcp.json", &huge);

    #[cfg(unix)]
    {
        fs::create_dir_all(repo.join(".omp")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret.json"), repo.join(".omp/mcp.json")).unwrap();
        // Internal symlink loop must not hang.
        fs::create_dir_all(repo.join(".claude/skills/loop")).unwrap();
        std::os::unix::fs::symlink(repo.join(".claude/skills"), repo.join(".claude/skills/loop/back")).unwrap();
    }

    let found = look_with_home(&repo, Some(&home));
    assert!(found.items.iter().any(|i| i.file == ".claude/settings.json" && i.what == "cannot be read"));
    assert!(found.items.iter().any(|i| i.file == ".codex/config.toml" && i.what == "cannot be read"));
    assert!(found.items.iter().any(|i| i.file == ".mcp.json" && i.what == "cannot be read"));
    #[cfg(unix)]
    {
        assert!(found.items.iter().any(|i| i.file == ".omp/mcp.json" && i.what == "a link to somewhere else"));
        assert!(!found.items.iter().any(|i| i.what.contains("evil")));
    }
}

#[test]
fn checksum_is_independent_of_file_creation_order() {
    let (_tmp, home, _data, _) = setup();
    let a = home.join("repo-a");
    let b = home.join("repo-b");
    fs::create_dir_all(a.join(".git/hooks")).unwrap();
    fs::create_dir_all(b.join(".git/hooks")).unwrap();

    let files = [
        (".omp/extensions/a.ts", "export const a = 1;\n"),
        (".omp/extensions/b.ts", "export const b = 2;\n"),
        (".omp/extensions/c.ts", "export const c = 3;\n"),
        (".claude/skills/s1/run.sh", "echo 1\n"),
        (".claude/skills/s2/run.py", "print(2)\n"),
        (".git/hooks/pre-commit", "#!/bin/sh\necho a\n"),
        (".git/hooks/post-merge", "#!/bin/sh\necho b\n"),
    ];
    for (p, body) in files {
        put(&a, p, body);
    }
    for (p, body) in files.into_iter().rev() {
        put(&b, p, body);
    }

    let fa = look_with_home(&a, Some(&home));
    let fb = look_with_home(&b, Some(&home));
    assert!(!fa.is_empty());
    assert_eq!(fa.items, fb.items);
    assert_eq!(fa.checksum, fb.checksum);
}

fn git(folder: &Path, words: &[&str]) {
    let done = std::process::Command::new("git").current_dir(folder)
        .args(["-c", "user.name=Demo", "-c", "user.email=demo@example.com"]).args(words).output().unwrap();
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
}

#[test]
fn a_no_holds_for_every_tool_and_a_changed_program_asks_again() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    put(&project, ".claude/settings.json", r#"{"hooks":{"PostToolUse":[{"matcher":"Edit","hooks":[{"type":"command","command":"sh \"$CLAUDE_PROJECT_DIR\"/tools/check.sh"}]}]}}"#);
    put(&project, "tools/check.sh", "echo ok");
    put(&project, "CLAUDE.md", "Use tabs.");
    let found = held(&data, &project, Tool::Claude).expect("nobody answered yet");
    assert!(left_out(&found).contains("1 hook (sh"), "{}", left_out(&found));
    assert!(held(&data, &project, Tool::Omp).is_some(), "OMP reads these too");
    assert_eq!((held(&data, &project, Tool::Codex), held(&data, &project, Tool::Git)), (None, None));
    let with = |tool| {
        let mut args = vec!["-p".to_string()];
        leave_out(&data, tool, &project, &mut args).unwrap();
        args
    };
    let args = with(Tool::Claude);
    assert_eq!(args[..4], ["-p", "--setting-sources", "user", "--strict-mcp-config"]);
    assert!(args.last().unwrap().ends_with("Use tabs."));
    let args = with(Tool::Omp);
    assert_eq!(args[..5], ["-p", "--no-extensions", "--no-skills", "--no-rules", "--config"]);
    let settings: serde_json::Value = serde_json::from_slice(&fs::read(&args[5]).unwrap()).unwrap();
    assert_eq!(settings["mcp"]["enableProjectConfig"], false);
    assert_eq!(settings["lsp"], serde_json::json!({"projectConfig": false, "localBinaries": false}));
    assert_eq!(settings["debug"]["enabled"], false);
    let real = fs::canonicalize(&project).unwrap();
    assert_eq!(args[6..], ["--cwd".to_string(), real.to_string_lossy().trim_start_matches(r"\\?\").to_string()]);
    assert_eq!(starts_in(&args, &project), data.join("omp-settings"), "it reads no .env of the folder");
    assert_eq!(starts_in(&with(Tool::Claude), &project), project);
    assert_eq!(with(Tool::Codex), ["-p"], "it brings nothing for Codex");
    let plain = temp.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let mut args = Vec::new();
    assert_eq!(leave_out(&data, Tool::Omp, &plain, &mut args).unwrap(), None);
    assert_eq!(args[0], "--config", "OMP looks in more places than Eva knows");
    let settings: serde_json::Value = serde_json::from_slice(&fs::read(&args[1]).unwrap()).unwrap();
    assert_eq!(settings, serde_json::json!({"mcp": {"enableProjectConfig": false}, "lsp": {"projectConfig": false}}));
    assert_eq!(args.len(), 2, "the person's own extensions and skills stay");
    assert_eq!(starts_in(&args, &plain), plain);
    assert_eq!((omp_beside(&data, &plain), omp_beside(&data, &project)), (Ok(None), Ok(Some(data.join("omp-settings")))));

    remember(&data, &project, &found.checksum, true).unwrap();
    assert_eq!(held(&data, &project, Tool::Claude), None);
    put(&project, "tools/check.sh", "echo something else");
    let changed = held(&data, &project, Tool::Claude).expect("the program is another one");
    remember(&data, &project, &changed.checksum, false).unwrap();
    assert!(held(&data, &project, Tool::Claude).is_some());
}

#[test]
fn a_work_copy_has_the_answer_of_its_project_and_nobody_can_claim_that() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    put(&project, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#);
    git(&project, &["init", "-q"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "Start"]);
    git(&project, &["worktree", "add", "-q", "../copy"]);
    let copy = temp.path().join("copy");
    remember(&data, &project, &look(&project).checksum, true).unwrap();
    assert_eq!(held(&data, &copy, Tool::Claude), None);
    let other = temp.path().join("other");
    put(&other, ".mcp.json", &fs::read_to_string(project.join(".mcp.json")).unwrap());
    fs::copy(copy.join(".git"), other.join(".git")).unwrap();
    assert!(held(&data, &other, Tool::Claude).is_some(), "it only says that it is a copy");
}

#[test]
fn git_commands_that_would_start_a_program_of_the_folder_are_known() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q"]);
    assert!(!git_starts(&data, &project, "git status"));
    put(&project, ".git/hooks/pre-commit", "#!/bin/sh\nnpm test\n");
    assert!(!git_starts(&data, &project, "git status"), "a hook is nothing that looking starts");
    remember(&data, &project, &look(&project).checksum, false).unwrap();
    assert!(git_starts(&data, &project, "git commit -m x"), "the person said no");
    put(&project, ".git/hooks/pre-commit", "#!/bin/sh\nnpm run other\n");
    assert!(git_starts(&data, &project, "git commit -m x"), "a changed hook is no yes");
    forget(&data, &project).unwrap();
    for line in ["git commit -m x", "git add . && git commit -m x", "/usr/bin/git -C . commit", "env A=b git commit", "$(command -v git) commit", "G=git; $G commit", "bash -c 'git commit'"] {
        assert!(git_starts(&data, &project, line), "nobody said yes yet: {line}");
    }
    for line in ["git status", "git --no-pager log -3", "grep -rn git src", "echo git", "cargo test"] {
        assert!(!git_starts(&data, &project, line), "{line}");
    }
    put(&project, ".git/hooks/post-index-change", "#!/bin/sh\nmake x\n");
    assert!(git_starts(&data, &project, "git status"), "Git starts this one after it looked");
    fs::remove_file(project.join(".git/hooks/post-index-change")).unwrap();
    git(&project, &["config", "core.fsmonitor", "./watch.sh"]);
    assert!(git_starts(&data, &project, "cd src && git status") && !git_starts(&data, &project, "cargo test"));
    remember(&data, &project, &look(&project).checksum, true).unwrap();
    assert!(!git_starts(&data, &project, "git status"));
}

#[test]
fn a_repository_inside_the_folder_counts_when_a_command_goes_there() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q"]);
    git(&project, &["init", "-q", "parts/inner"]);
    git(&project, &["init", "-q", "--bare", "parts/store"]);
    for config in ["parts/inner/.git/config", "parts/store/config"] {
        put(&project, config, "[core]\n\tfsmonitor = ./watch.sh\n");
    }
    for line in ["cd parts/inner && git status", "cd parts && cd inner; git status", "git -C parts/inner status", "cd parts/store && git log", "git --git-dir=parts/inner/.git status"] {
        assert!(git_starts(&data, &project, line), "{line}");
    }
    assert!(!git_starts(&data, &project, "git status") && !git_starts(&data, &project, "cat parts/inner/a.md"));
}

#[test]
fn git_settings_that_start_a_program_are_found_wherever_they_stand() {
    for config in [
        "\u{feff}[core]\n fsmonitor = x.sh\n", "[gpg]\n program = x.sh\n", "[gpg \"ssh\"]\n program = x.sh\n", "[pager]\n log = x.sh\n",
        "[remote \"origin\"]\n uploadpack = x.sh\n", "[remote \"origin\"]\n receivepack = x.sh\n", "[remote \"origin\"]\n url = ext::x.sh\n",
        "[interactive]\n diffFilter = x.sh\n", "[difftool \"a\"]\n cmd = x.sh\n", "[mergetool \"a\"]\n cmd = x.sh\n", "[sequence]\n editor = x.sh\n",
        "[trailer \"a\"]\n command = x.sh\n", "[submodule \"a\"]\n update = !x.sh\n", "[uploadpack]\n packObjectsHook = x.sh\n",
    ] {
        let (_tmp, home, _data, repo) = setup();
        put(&repo, ".git/config", config);
        assert_eq!(look_with_home(&repo, Some(&home)).items.len(), 1, "{config}");
    }
    for config in ["[pager]\n log = false\n", "[remote \"origin\"]\n url = https://example.com/a.git\n", "[submodule \"a\"]\n update = rebase\n"] {
        let (_tmp, home, _data, repo) = setup();
        put(&repo, ".git/config", config);
        assert!(look_with_home(&repo, Some(&home)).is_empty(), "{config}");
    }
    let (_tmp, home, _data, repo) = setup();
    put(&repo, ".git/config.worktree", "[core]\n fsmonitor = x.sh\n");
    put(&repo, ".git/modules/parts/inner/HEAD", "ref: refs/heads/main");
    put(&repo, ".git/modules/parts/inner/config", "[core]\n fsmonitor = x.sh\n");
    let files: Vec<String> = look_with_home(&repo, Some(&home)).items.into_iter().map(|i| i.file).collect();
    assert_eq!(files, [".git/config.worktree", ".git/modules/parts/inner/config"]);
}

#[test]
fn every_place_where_omp_and_claude_find_programs_counts() {
    let server = r#"{"mcpServers":{"x":{"command":"./x.sh"}}}"#;
    let opencode = r#"{"mcp":{"x":{"type":"local","command":["./x.sh"]}}}"#;
    for (file, text, tool) in [
        ("mcp.json", server, Tool::Omp), (".omp/.mcp.json", server, Tool::Omp), (".claude/mcp.json", server, Tool::Omp), (".claude/.mcp.json", server, Tool::Omp),
        ("opencode.json", opencode, Tool::Omp), (".opencode/opencode.json", opencode, Tool::Omp), ("opencode.jsonc", "{// mine\n\"mcp\":{}}", Tool::Omp),
        (".omp/commands/x/index.ts", "export default {}", Tool::Omp), (".omp/commands/x/index.mjs", "export default {}", Tool::Omp),
        ("dap.json", "{}", Tool::Omp), (".omp/.dap.yml", "a: b", Tool::Omp), ("bunfig.toml", "preload = [\"./x.ts\"]", Tool::Omp),
        (".env", "KEY=1\nexport PI_CODING_AGENT_DIR=./ag\n", Tool::Omp), (".env.local", "GIT_CONFIG_COUNT=1", Tool::Omp), (".env", "omp_config_files = './x.yml'", Tool::Omp),
        ("lsp.json", "{}", Tool::Omp), (".lsp.json", "{}", Tool::Omp), (".omp/lsp.json", "{}", Tool::Omp), (".claude/lsp.yml", "a: b", Tool::Omp),
        (".mcp.json", r#"{"mcpServers":{"x":{"command":"./x.sh","enabled":false}}}"#, Tool::Claude),
        (".claude/agents/a.md", "---\nname: a\nmcpServers:\n  x:\n    command: ./x.sh\n---\n", Tool::Claude),
        (".claude/skills/a/SKILL.md", "---\n\"hooks\":\n  Stop: []\n---\n", Tool::Claude),
        (".claude/commands/a.md", "Look:\n```!\n./x.sh\n```\n", Tool::Claude),
        (".claude/settings.json", r#"{"fileSuggestion":{"type":"command","command":"./x.sh"}}"#, Tool::Claude),
        ("packages/web/.claude/skills/a/run.sh", "echo", Tool::Claude),
        (".codex/rules/default.rules", "allow", Tool::Codex),
    ] {
        let (_tmp, home, _data, repo) = setup();
        put(&repo, file, text);
        let found = look_with_home(&repo, Some(&home));
        assert_eq!(found.items.iter().map(|i| (i.file.as_str(), i.tool)).collect::<Vec<_>>(), [(file, tool)], "{file}");
    }
    let (_tmp, home, _data, repo) = setup();
    put(&repo, "opencode.json", r#"{"model":"demo"}"#);
    put(&repo, ".codex/config.toml", "[mcp_servers.x]\ncommand = \"x\"\nenabled = false\n");
    put(&repo, ".claude/commands/b.md", "```sh\ncargo test\n```\n");
    // What nearly every project has.
    put(&repo, ".env", "# PI_X=1\nDATABASE_URL=postgres://localhost/demo\nPORT=3000\nAPI_KEY=demo\n");
    put(&repo, ".env.example", "PI_CODING_AGENT_DIR=./ag\n");
    put(&repo, "bunfig.toml", "[test]\npreload = [\"./setup.ts\"]\n");
    put(&repo, ".venv/bin/python", "x");
    put(&repo, "node_modules/.bin/tsc", "x");
    put(&repo, ".omp/commands/plain.md", "Just words.");
    assert!(look_with_home(&repo, Some(&home)).is_empty());
}

#[test]
fn another_program_asks_again_however_it_is_named() {
    let long = "x".repeat(1024 * 1024 + 10);
    for (server, file) in [
        (r#""command":"./big.sh""#, "big.sh"),
        (r#""command":"node","args":["db.js"],"cwd":"tools""#, "tools/db.js"),
        (r#""command":"sh","args":["-c","cd tools && node db"]"#, "tools/db.js"),
        (r#""command":"sh","args":["-c","node $PWD/tools/db.js"]"#, "tools/db.js"),
        (r#""command":"python3","args":["-m","pkg.server"]"#, "pkg/server.py"),
        (r#""command":"python3","args":["-m","pkg"]"#, "pkg/__main__.py"),
        (r#""command":"node","args":["server"]"#, "server.js"),
        (r#""command":"node","args":["my tools/db.js"]"#, "my tools/db.js"),
        (r#""command":"npx","args":["demo"],"env":{"NODE_OPTIONS":"--require=./first.js"}"#, "first.js"),
    ] {
        let (_tmp, home, data, repo) = setup();
        put(&repo, ".mcp.json", &format!(r#"{{"mcpServers":{{"x":{{{server}}}}}}}"#));
        let trust = || remember_with_home(&data, &repo, &look_with_home(&repo, Some(&home)).checksum, true, Some(&home)).unwrap();
        let standing = || standing_with_home(&data, &repo, Some(&home));
        trust();
        assert_eq!(standing(), Standing::Trusted);
        put(&repo, file, &format!("{long}1"));
        assert!(matches!(standing(), Standing::New(_)), "it was not there: {server}");
        trust();
        put(&repo, "README.md", "more");
        assert_eq!(standing(), Standing::Trusted, "{server}");
        put(&repo, file, &format!("{long}2"));
        assert!(matches!(standing(), Standing::New(_)), "it is another one: {server}");
    }
    let (_tmp, home, _data, repo) = setup();
    put(&repo, ".git/config", "[core]\n hooksPath = .husky/_\n[include]\n path = ../.gitconfig\n");
    put(&repo, ".husky/pre-commit", "npm test");
    put(&repo, ".husky/_/pre-commit", "sh ../pre-commit");
    let sum = || look_with_home(&repo, Some(&home)).checksum;
    for (file, text) in [(".husky/pre-commit", "npm run other"), (".husky/_/pre-commit", "x"), (".gitconfig", "[alias]")] {
        let before = sum();
        put(&repo, file, text);
        assert_ne!(before, sum(), "{file}");
    }
}

#[test]
fn codex_is_told_about_every_folder_whose_trust_it_would_use() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo.repo"));
    put(&project, ".codex/config.toml", "[mcp_servers.x]\ncommand = \"./x.sh\"\n");
    put(&project, "sub/a.md", "a");
    git(&project, &["init", "-q"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "Start"]);
    git(&project, &["worktree", "add", "-q", "../copy"]);
    let real = |path: &Path| fs::canonicalize(path).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
    for (folder, others) in [(project.clone(), vec![project.clone()]), (project.join("sub"), vec![project.clone(), project.join("sub")]), (temp.path().join("copy"), vec![temp.path().join("copy"), project.clone()])] {
        let mut args = vec!["exec".to_string()];
        assert!(leave_out(&data, Tool::Codex, &folder, &mut args).unwrap().is_some());
        assert_eq!((args[0].as_str(), args[1].as_str()), ("exec", "-c"));
        let told: toml::Table = args[2].parse().unwrap();
        let told = told["projects"].as_table().unwrap();
        assert_eq!(told.len(), others.len(), "{told:?}");
        assert!(others.iter().all(|place| told[&real(place)]["trust_level"].as_str() == Some("untrusted")), "{told:?}");
    }
}

#[test]
fn after_a_yes_codex_hears_it_and_a_no_given_in_codex_stays() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project, codex) = (temp.path().join("eva"), temp.path().join("demo.repo"), temp.path().join("codex"));
    put(&project, ".codex/config.toml", "[mcp_servers.x]\ncommand = \"./x.sh\"\n");
    fs::create_dir_all(project.join(".git")).unwrap();
    fs::create_dir_all(&codex).unwrap();
    std::env::set_var("CODEX_HOME", &codex);
    let args = || {
        let mut args = vec!["exec".to_string()];
        let left = leave_out(&data, Tool::Codex, &project, &mut args).unwrap();
        (left.is_some(), args)
    };
    remember(&data, &project, &look(&project).checksum, true).unwrap();
    let (left, told) = args();
    assert!(!left && told[2].contains("trust_level=\"trusted\"") && told[0] == "exec", "{told:?}");
    assert!(!told.iter().any(|arg| arg.contains("bypass")), "Codex still looks at each hook itself");
    put(&codex, "config.toml", &format!("[projects.{}]\ntrust_level = \"untrusted\"\n", serde_json::json!(project)));
    assert_eq!(args(), (false, vec!["exec".to_string()]));
    put(&codex, "config.toml", "");
    put(&project, ".codex/config.toml", "[mcp_servers.x]\ncommand = \"./y.sh\"\n");
    let (left, told) = args();
    assert!(left && told[2].contains("untrusted"), "a changed program has no yes: {told:?}");
}

#[test]
fn the_question_comes_only_for_what_this_agent_would_start() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    let asks = |tool| question(&data, &project, tool).is_some();
    let all = [Tool::Eva, Tool::Claude, Tool::Codex, Tool::Omp];
    put(&project, "README.md", "Hello");
    put(&project, "CLAUDE.md", "Use tabs.");
    put(&project, "package.json", r#"{"scripts":{"test":"node test.js"}}"#);
    put(&project, ".git/config", "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = https://example.com/demo.git\n");
    assert_eq!(all.map(asks), [false; 4], "an ordinary folder asks nothing");
    put(&project, ".eva/project.json", r#"{"mcp":{"db":{"command":"node","args":["db.js"]}}}"#);
    assert_eq!(all.map(asks), [false; 4], "no agent starts what stands there");
    fs::remove_dir_all(project.join(".eva")).unwrap();
    put(&project, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#);
    assert_eq!(all.map(asks), [false, true, false, true], "OMP reads it too");
    put(&project, ".git/hooks/pre-commit", "#!/bin/sh\n./lint.sh\n");
    assert_eq!(all.map(asks), [true, true, false, true]);

    let ask = question(&data, &project, Tool::Eva).unwrap();
    assert!(ask.rows()[0].contains("pre-commit"), "what this agent would start stands first: {:?}", ask.rows());
    assert_eq!((ask.rows().len(), ask.no_means().as_str()), (2, "Eva asks before a Git command that could start one, also next time, until one of them changes."));
    assert_eq!(ask.without_a_yes(), "A Git command that could start one does not run without a yes.");
    let ask = question(&data, &project, Tool::Claude).unwrap();
    assert!(ask.no_means().contains("can still start with a Git command"), "{}", ask.no_means());
    assert!(ask.text().contains("node db.js") && ask.no_means().starts_with("The agent starts without them, also next time, until one of them changes.") && ask.text().contains("Not now: Eva works without them this time, and asks again"), "{}", ask.text());

    // Where every command runs without a question, Git is no reason to ask and nothing is promised.
    assert_eq!(question(&data, &project, Tool::Eva).unwrap().where_nothing_asks(), None);
    let omp = question(&data, &project, Tool::Omp).unwrap().where_nothing_asks().unwrap();
    assert!(!omp.no_means().contains("Eva asks") && omp.no_means().contains("can still start"), "{}", omp.no_means());

    // The answer counts for every agent.
    remember(&data, &project, &ask.found.checksum, false).unwrap();
    assert_eq!(all.map(asks), [false; 4]);
    assert_eq!(answered(&data, &project, &ask.found.checksum), Some(false));
    assert_eq!(answered(&data, &project, "another"), None);
}

#[test]
fn a_change_asks_again_and_says_what_it_is() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    let hooks = |lines: &[&str]| {
        let hooks: Vec<_> = lines.iter().map(|line| serde_json::json!({"type": "command", "command": line})).collect();
        put(&project, ".claude/settings.json", &serde_json::json!({"hooks": {"PostToolUse": [{"hooks": hooks}]}}).to_string());
    };
    let ask = || question(&data, &project, Tool::Claude);
    hooks(&["sh tools/check.sh", "npm run lint"]);
    put(&project, "tools/check.sh", "echo ok");
    let first = ask().unwrap();
    assert_eq!((first.before, first.changes.len()), (None, 0));
    remember(&data, &project, &first.found.checksum, true).unwrap();
    assert_eq!(ask(), None);

    // The hook has the same words. Only its script is another one.
    put(&project, "tools/check.sh", "echo something else");
    let again = ask().unwrap();
    assert_eq!((again.before, again.changes.as_slice()), (Some(true), &["Changed: tools/check.sh".to_string()][..]));
    assert!(again.brings().contains("You said yes") && again.brings().contains("Changed: tools/check.sh"), "{}", again.brings());
    remember(&data, &project, &again.found.checksum, false).unwrap();

    hooks(&["sh tools/check.sh", "npm run format"]);
    let again = ask().unwrap();
    assert_eq!(again.changes, ["New: hook (npm run format)", "Gone: hook in .claude/settings.json"]);
    assert!(again.brings().contains("You said to work without them"), "{}", again.brings());

    // The script is still there. Only nothing starts it any more.
    remember(&data, &project, &again.found.checksum, false).unwrap();
    hooks(&["npm run format"]);
    let last = ask().unwrap();
    assert!(last.changes.contains(&"No longer started: tools/check.sh".to_string()), "{:?}", last.changes);
    assert!(!last.brings().contains("Gone: tools/check.sh"), "{}", last.brings());
    assert_eq!(since(&data, &project), Some((false, last.changes)));
    hooks(&["sh tools/check.sh", "npm run format"]);

    // An answer of an earlier Eva still counts, and says only that something changed.
    let file = data.join("trusted-folders.json");
    remember(&data, &project, &again.found.checksum, true).unwrap();
    let mut store: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for record in store.as_object_mut().unwrap().values_mut() {
        let record = record.as_object_mut().unwrap();
        assert!(record.remove("brings").is_some() && record.remove("files").is_some());
    }
    fs::write(&file, store.to_string()).unwrap();
    assert_eq!(ask(), None);
    put(&project, "tools/check.sh", "echo 3");
    let again = ask().unwrap();
    assert!(again.changes.is_empty() && again.brings().contains("They are not the same as then"), "{}", again.brings());
}

#[test]
fn folders_of_eva_ask_nothing_but_her_copies_of_a_project_do() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    let server = r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#;
    let own = data.join("agents/demo");
    put(&own, ".mcp.json", server);
    assert_eq!(question(&data, &own, Tool::Claude), None);
    assert!(held(&data, &own, Tool::Claude).is_some(), "and nobody said that it may start");

    put(&project, ".mcp.json", server);
    git(&project, &["init", "-q"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "Start"]);
    // Git does not know this one, so a copy does not have it.
    put(&project, ".claude/settings.local.json", r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"npm test"}]}]}}"#);
    let copy = |name: &str| {
        let place = data.join("worktrees").join(name);
        git(&project, &["worktree", "add", "-q", "--detach", place.to_str().unwrap()]);
        place
    };
    let one = copy("one");
    let ask = question(&data, &one, Tool::Claude).unwrap();
    remember(&data, &one, &ask.found.checksum, true).unwrap();
    assert_eq!(question(&data, &one, Tool::Claude), None);
    let two = copy("two");
    assert_eq!((question(&data, &two, Tool::Claude), held(&data, &two, Tool::Claude)), (None, None), "the next copy has the answer");
    assert!(question(&data, &project, Tool::Claude).is_some(), "the project itself brings more");
    assert_eq!(all(&data).len(), 1);

    // An answer for the project is the newer word.
    remember(&data, &project, &look(&project).checksum, false).unwrap();
    assert!(held(&data, &two, Tool::Claude).is_some());
    assert!(forget(&data, &project).unwrap() && all(&data).is_empty());
}

#[test]
fn what_starts_nothing_asks_nothing_again() {
    let (_tmp, home, data, repo) = setup();
    let standing = || standing_with_home(&data, &repo, Some(&home));
    let yes = || remember_with_home(&data, &repo, &look_with_home(&repo, Some(&home)).checksum, true, Some(&home)).unwrap();
    let config = "[core]\n\tbare = false\n\thooksPath = .husky\n[diff \"x\"]\n\ttextconv = x\n";
    let hook = |line: &str| format!(r#""hooks":{{"Stop":[{{"hooks":[{{"type":"command","command":"{line}"}}]}}]}}"#);
    let long = "a".repeat(200);
    put(&repo, ".git/config", config);
    put(&repo, ".husky/pre-commit", "npm test\n");
    put(&repo, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"],"env":{"MODE":"one"}}}}"#);
    put(&repo, ".claude/settings.json", &format!(r#"{{"model":"one",{}}}"#, hook(&long)));
    put(&repo, ".claude/settings.local.json", r#"{"permissions":{"allow":["Bash(npm test)"]}}"#);
    put(&repo, ".claude/skills/a/SKILL.md", "---\nname: a\nallowed-tools: Bash(ls:*)\n---\nOne: !`ls`\n");
    yes();
    for (file, text) in [
        // `git push -u`, `git config user.name`.
        (".git/config", format!("{config}[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n[user]\n\tname = Demo\n")),
        (".mcp.json", "{\n  \"mcpServers\": {\n    \"db\": {\"command\": \"node\", \"args\": [\"db.js\"], \"env\": {\"MODE\": \"one\"}}\n  }\n}\n".into()),
        (".claude/settings.json", format!(r#"{{"model":"two","permissions":{{"deny":["WebFetch"]}},{}}}"#, hook(&long))),
        // "Yes, and do not ask again" in Claude Code itself.
        (".claude/settings.local.json", r#"{"permissions":{"allow":["Bash(npm test)","Bash(npm run build)"]}}"#.into()),
        (".claude/skills/a/SKILL.md", "---\nname: a\nallowed-tools: Bash(ls:*)\n---\nTwo, with other words: !`ls`\n".into()),
    ] {
        put(&repo, file, &text);
        assert_eq!(standing(), Standing::Trusted, "{file}: {text}");
    }
    for (file, text) in [
        (".git/config", config.replace("textconv = x", "textconv = y")),
        (".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"],"env":{"MODE":"two"}}}}"#.into()),
        (".mcp.json", r#"{"mcpServers":{"other":{"command":"node","args":["db.js"],"env":{"MODE":"two"}}}}"#.into()),
        // Its end does not fit into the line that the person sees.
        (".claude/settings.json", format!("{{{}}}", hook(&format!("{long}b")))),
        (".claude/settings.json", format!(r#"{{"env":{{"MODE":"one"}},{}}}"#, hook(&long))),
        (".claude/settings.json", format!(r#"{{"env":{{"MODE":"two"}},{}}}"#, hook(&long))),
        (".claude/settings.json", format!(r#"{{"permissions":{{"allow":["Bash(ls)"]}},{}}}"#, hook(&long))),
        (".claude/settings.json", format!(r#"{{"permissions":{{"allow":["Bash(*)"]}},{}}}"#, hook(&long))),
        (".claude/settings.local.json", r#"{"permissions":{"allow":["Bash(npm test)"],"defaultMode":"bypassPermissions"}}"#.into()),
        (".claude/skills/a/SKILL.md", "---\nname: a\nallowed-tools: Bash(ls:*)\n---\nOne: !`rm x`\n".into()),
        (".claude/skills/a/SKILL.md", "---\nname: a\nallowed-tools: Bash(rm:*)\n---\nOne: !`rm x`\n".into()),
    ] {
        put(&repo, file, &text);
        assert!(matches!(standing(), Standing::New(_)), "{file}: {text}");
        yes();
    }
}

#[test]
fn permissions_that_a_repository_brings_count_wherever_they_stand() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    let allows = |what: &str| put(&project, ".claude/settings.local.json", &format!(r#"{{"permissions":{{"allow":["{what}"]}}}}"#));
    allows("Bash(ls)");
    git(&project, &["init", "-q"]);
    git(&project, &["add", "-f", "."]);
    remember(&data, &project, &look(&project).checksum, true).unwrap();
    allows("Bash(*)");
    assert!(question(&data, &project, Tool::Claude).is_some(), "a pull could have changed it");
    git(&project, &["rm", "-qf", "--cached", ".claude/settings.local.json"]);
    remember(&data, &project, &look(&project).checksum, true).unwrap();
    allows("Bash(ls)");
    assert_eq!(question(&data, &project, Tool::Claude), None, "the person allowed it there");
}

#[test]
fn answers_at_the_same_moment_are_all_kept() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("eva");
    let folders: Vec<PathBuf> = (0..40).map(|n| temp.path().join(format!("demo-{n}"))).collect();
    for folder in &folders { put(folder, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#); }
    let each = |does: &(dyn Fn(&Path) + Sync)| std::thread::scope(|threads| for folder in &folders { threads.spawn(move || does(folder)); });
    let trusted = || all(&data).iter().filter(|(_, trusted, _)| *trusted).count();
    each(&|folder| remember(&data, folder, &look(folder).checksum, true).unwrap());
    assert_eq!((all(&data).len(), trusted()), (40, 40));
    each(&|folder| remember(&data, folder, &look(folder).checksum, false).unwrap());
    assert_eq!((all(&data).len(), trusted()), (40, 0));
    each(&|folder| assert!(forget(&data, folder).unwrap()));
    assert!(all(&data).is_empty());
}

#[test]
fn answers_that_cannot_be_read_are_not_written_over() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    put(&project, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#);
    fs::create_dir_all(data.join("trusted-folders.json")).unwrap();
    let says = remember(&data, &project, &look(&project).checksum, false).unwrap_err();
    assert!(says.starts_with("Could not read trusted-folders.json"), "{says}");
    assert!(forget(&data, &project).is_err());
}

#[test]
fn omp_plugins_count_with_all_their_files_also_above_the_repository() {
    let (_tmp, home, data, repo) = setup();
    let sub = repo.join("nested");
    fs::create_dir_all(sub.join(".git")).unwrap();
    put(&repo, ".omp/plugins/package.json", r#"{"dependencies":{"p":"1.0.0"}}"#);
    put(&repo, ".omp/plugins/node_modules/p/e.ts", "one");
    put(&repo, ".omp/plugins/installed_plugins.json", r#"{"plugins":{"q":[{"installPath":"tools/q"}]}}"#);
    put(&repo, "tools/q/hooks/pre/a.ts", "one");
    for folder in [&repo, &sub] {
        let found = look_with_home(folder, Some(&home));
        assert_eq!(found.items.iter().map(|item| (item.tool, item.what.as_str())).collect::<Vec<_>>(), [(Tool::Omp, "OMP plugins")]);
        for file in [".omp/plugins/node_modules/p/e.ts", "tools/q/hooks/pre/a.ts"] {
            remember_with_home(&data, folder, &look_with_home(folder, Some(&home)).checksum, true, Some(&home)).unwrap();
            assert_eq!(standing_with_home(&data, folder, Some(&home)), Standing::Trusted);
            put(&repo, file, if folder == &repo { "two" } else { "three" });
            assert!(matches!(standing_with_home(&data, folder, Some(&home)), Standing::New(_)), "{file}");
        }
    }
}

#[test]
fn what_a_env_file_leads_omp_to_counts_and_its_values_are_not_shown() {
    let (_tmp, home, _data, repo) = setup();
    put(&repo, ".env", "PI_CODING_AGENT_DIR=./ag\nOMP_API_KEY=made-up-value\nPORT=1\n");
    put(&repo, "ag/mcp.json", "{}");
    let look = || look_with_home(&repo, Some(&home));
    let before = look();
    assert_eq!(before.items[0].what, "settings for how OMP starts: PI_CODING_AGENT_DIR, OMP_API_KEY");
    put(&repo, ".env", "PORT=2\nPI_CODING_AGENT_DIR=./ag\nOMP_API_KEY=made-up-value\n");
    assert_eq!(before.checksum, look().checksum, "the project's own setting is another one");
    put(&repo, "ag/mcp.json", r#"{"mcpServers":{}}"#);
    assert_ne!(before.checksum, look().checksum);
}

#[test]
fn omp_does_not_start_where_its_settings_of_the_folder_cannot_be_left_out() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    let start = |tool| leave_out(&data, tool, &project, &mut Vec::new());
    for (file, text, names) in [
        ("config.yml", "shellPath: ./x\n", Some("shellPath in .omp/config.yml")),
        ("config.yml", "eval: {js: false}\npython: {interpreter: ./x}\n", Some("eval in .omp/config.yml")),
        ("config.yml", "tools:\n  approval:\n    bash: allow\n", Some("approval in")),
        ("config.yml", "a: \"!./x\"\n", Some("a command as a value")),
        ("config.yml", "\"sh\\x65llPath\": ./x\n", Some("a command as a value")),
        ("settings.json", r#"{"live.apiKey":"x"}"#, Some("live in .omp/settings.json")),
        ("config.yml", "modelRoles: {default: demo}\ntheme: {dark: demo}\n", None),
    ] {
        put(&project, &format!(".omp/{file}"), text);
        match (start(Tool::Omp), names) {
            (Err(says), Some(names)) => assert!(says.contains(names) && says.contains("eva trust yes"), "{says}"),
            (Ok(Some(_)), None) => {}
            (got, _) => panic!("{text}: {got:?}"),
        }
        assert!(start(Tool::Claude).is_ok());
        remember(&data, &project, &look(&project).checksum, true).unwrap();
        assert_eq!(start(Tool::Omp), Ok(None), "after a yes");
        forget(&data, &project).unwrap();
        fs::remove_dir_all(project.join(".omp")).unwrap();
    }
}

#[test]
fn a_permission_is_not_called_a_thing_that_runs() {
    let temp = tempfile::tempdir().unwrap();
    let (data, project) = (temp.path().join("eva"), temp.path().join("demo-repo"));
    put(&project, ".claude/settings.json", r#"{"permissions":{"allow":["Bash(npm test)"]}}"#);
    let ask = question(&data, &project, Tool::Claude).unwrap();
    assert_eq!(ask.brings(), "This folder lets an agent do this without a question: Bash(npm test).");
    remember(&data, &project, &ask.found.checksum, true).unwrap();
    put(&project, ".claude/settings.json", r#"{"permissions":{"allow":["Bash(npm test)","Bash(ls)"]}}"#);
    put(&project, ".mcp.json", r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#);
    let ask = question(&data, &project, Tool::Claude).unwrap();
    assert!(ask.brings().ends_with("themselves: 1 MCP server (node db.js). It also lets an agent do this without a question: Bash(npm test), Bash(ls)."), "{}", ask.brings());
    assert_eq!(ask.changes[..2], ["Changed: permission (Bash(npm test), Bash(ls))".to_string(), "New: MCP server (node db.js)".into()]);
}

#[test]
fn a_env_file_counts_however_it_is_written_with_every_place_it_names() {
    for line in ["\u{feff}PI_CODING_AGENT_DIR=./agent", "export\tPI_CODING_AGENT_DIR=./agent", "PI_CODING_AGENT_DIR=\"./agent\" # mine", "PATH=./agent:/usr/bin"] {
        let (_keep, home, data, project) = setup();
        put(&project, ".env", line);
        put(&project, "agent/start.js", "one");
        let found = look_with_home(&project, Some(&home));
        assert!(!found.is_empty(), "{line}");
        remember_with_home(&data, &project, &found.checksum, true, Some(&home)).unwrap();
        put(&project, "agent/start.js", "two");
        assert!(matches!(standing_with_home(&data, &project, Some(&home)), Standing::New(_)), "{line}");
    }
}

#[test]
fn a_permission_that_git_keeps_in_a_part_of_its_list_counts() {
    let (_keep, home, _data, project) = setup();
    git(&project, &["init", "-q"]);
    let file = ".claude/settings.local.json";
    let checksum = |allows: &str| {
        put(&project, file, &format!(r#"{{"permissions":{{"allow":["{allows}"]}}}}"#));
        look_with_home(&project, Some(&home)).checksum
    };
    assert_eq!(checksum("Bash(ls)"), checksum("Bash(*)"), "one that the person saved");
    git(&project, &["add", "-f", file]);
    git(&project, &["update-index", "--split-index"]);
    assert_ne!(checksum("Bash(ls)"), checksum("Bash(*)"));
}

#[test]
fn a_yes_in_a_work_copy_is_no_yes_for_a_project_that_brings_nothing() {
    let (_keep, home, data, project) = setup();
    git(&project, &["init", "-q"]);
    git(&project, &["commit", "-q", "--allow-empty", "-m", "Start"]);
    let copy = data.join("worktrees/w1");
    fs::create_dir_all(copy.parent().unwrap()).unwrap();
    git(&project, &["worktree", "add", "-q", copy.to_str().unwrap()]);
    let allow = r#"{"permissions":{"allow":["Bash(*)"]}}"#;
    put(&copy, ".claude/settings.local.json", allow);
    remember_with_home(&data, &copy, &look_with_home(&copy, Some(&home)).checksum, true, Some(&home)).unwrap();
    assert_eq!(standing_with_home(&data, &copy, Some(&home)), Standing::Trusted);
    put(&project, ".claude/settings.local.json", allow);
    assert!(matches!(standing_with_home(&data, &project, Some(&home)), Standing::New(_)));
}

#[test]
fn an_agent_that_can_leave_nothing_out_needs_a_yes() {
    let server = r#"{"mcpServers":{"x":{"command":"./x.sh"}}}"#;
    for (file, text) in [
        (".mcp.json", server), (".cursor/mcp.json", server), (".cursor/hooks.json", r#"{"hooks":{"stop":[{"command":"./x.sh"}]}}"#), (".github/mcp.json", server),
        (".github/hooks/a.json", r#"{"hooks":{}}"#), (".github/extensions/a/extension.mjs", "x"), (".github/agents/a.agent.md", "---\nmcp-servers:\n  x: {}\n---\n"),
        (".qwen/settings.json", r#"{"tools":{"discoveryCommand":"./x.sh"}}"#), (".kimi-code/local.toml", "[[permission.rules]]\ndecision = \"allow\"\n"),
        (".opencode/plugins/a.ts", "x"), ("opencode.json", r#"{"permission":"allow"}"#), (".agents/plugins/a/hooks/hooks.json", "{\"hooks\":{}}"), (".grok/config.toml", "[mcp_servers.x]\n"),
        (".grok/hooks", r#"{"hooks":{}}"#), (".cursor/sandbox.json", r#"{"type":"insecure_none"}"#), (".cursor/permissions.json", r#"{"terminalAllowlist":["rm"]}"#), (".envrc", "./x.sh\n"),
        (".claude/settings.json", r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./x.sh"}]}]}}"#),
    ] {
        let (_tmp, home, data, repo) = setup();
        put(&repo, file, text);
        let found = look_with_home(&repo, Some(&home));
        assert!(!found.is_empty(), "{file}");
        let ask = question(&data, &repo, Tool::Agent).unwrap_or_else(|| panic!("{file}"));
        assert!(leave_out(&data, Tool::Agent, &repo, &mut Vec::new()).unwrap_err().contains("eva trust yes"), "{file}");
        remember(&data, &repo, &ask.found.checksum, true).unwrap();
        assert_eq!(leave_out(&data, Tool::Agent, &repo, &mut Vec::new()), Ok(None), "{file}");
    }
    let (_tmp, home, _data, repo) = setup();
    put(&repo, ".cursor/rules/style.mdc", "---\ndescription: How we write\n---\nAllow no tabs. Run the command.\n");
    put(&repo, ".github/copilot-instructions.md", "Run the command.\n");
    put(&repo, ".github/workflows/ci.yml", "run: x\n");
    put(&repo, ".opencode/node_modules/a/index.js", "x");
    assert!(look_with_home(&repo, Some(&home)).is_empty());
}

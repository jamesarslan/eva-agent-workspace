#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eva_lookaround::{
    extract_remote_host, look, look_with_options, Certainty, GitRunner, LookError, LookOptions,
    RealGitRunner, RiskKind,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFolder {
    path: PathBuf,
}

impl TempFolder {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eva-lookaround-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(full, content).expect("write fixture file");
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct NoGitRunner;
impl GitRunner for NoGitRunner {
    fn run(&self, _repo: &Path, _args: &[&str]) -> Option<String> {
        None
    }
}

fn run_git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .args(["-C"])
        .arg(repo)
        .args(args)
        .status()
        .expect("run git in temp repo");
    assert!(status.success(), "git {:?} failed", args);
}

#[test]
fn standalone_python_generator_does_not_add_empty_unittest_run() {
    let dir = TempFolder::new("node-generator");
    dir.write("package.json", r#"{"scripts":{"test":"node --test"}}"#);
    dir.write("Orbit.py", "# Blender scene generator\n");
    dir.write("tests/model.test.mjs", "// Asset checks\n");
    let inspect = || look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    let report = inspect();
    assert_eq!(report.proposed_check.commands, vec!["npm test"]);
    assert!(!report.build_tools.iter().any(|t| t.name == "unittest"));

    dir.write("tests/test_generator.py", "import unittest\n");
    let report = inspect();
    let unit = report
        .build_tools
        .iter()
        .find(|t| t.name == "unittest")
        .unwrap();
    assert_eq!(unit.evidence, vec!["tests/test_generator.py"]);

    let python = TempFolder::new("python-build");
    python.write(
        "pyproject.toml",
        "[build-system]\nrequires = [\"setuptools\"]\n",
    );
    let report = look_with_options(python.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    assert!(report.build_tools.iter().any(|t| t.build.is_some()));
}

#[test]
fn detects_each_build_tool_and_commands() {
    // 1. Rust (cargo)
    {
        let dir = TempFolder::new("rust");
        dir.write("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
        dir.write("src/lib.rs", "#[test]\nfn it_works() {}\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let cargo = report.build_tools.iter().find(|t| t.name == "cargo").unwrap();
        assert_eq!(cargo.test.as_ref().unwrap().command, "cargo test");
        assert_eq!(cargo.test.as_ref().unwrap().certainty, Certainty::Usual);
        assert_eq!(cargo.lint.as_ref().unwrap().command, "cargo clippy --all-targets");
        assert_eq!(cargo.build.as_ref().unwrap().command, "cargo build");
        assert_eq!(cargo.evidence, vec!["Cargo.toml"]);
    }

    // 2. JavaScript / TypeScript (npm, pnpm, yarn, bun with package.json scripts)
    for (pm, lockfile) in [
        ("npm", "package-lock.json"),
        ("pnpm", "pnpm-lock.yaml"),
        ("yarn", "yarn.lock"),
        ("bun", "bun.lock"),
    ] {
        let dir = TempFolder::new(pm);
        dir.write(
            "package.json",
            r#"{"name":"demo","scripts":{"test":"vitest","lint":"eslint .","build":"tsc"}}"#,
        );
        dir.write(lockfile, "");
        dir.write("src/index.ts", "export const x = 1;\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == pm).unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, format!("{pm} test"));
        assert_eq!(tool.test.as_ref().unwrap().certainty, Certainty::Stated);
        assert_eq!(tool.lint.as_ref().unwrap().command, format!("{pm} run lint"));
        assert_eq!(tool.build.as_ref().unwrap().command, format!("{pm} run build"));
        assert!(tool.evidence.contains(&"package.json".to_string()));
        assert!(tool.evidence.contains(&lockfile.to_string()));
    }

    // 3. Python (pytest, unittest, tox, nox)
    {
        let dir = TempFolder::new("pytest");
        dir.write(
            "pyproject.toml",
            "[build-system]\nrequires = [\"setuptools\"]\n[tool.pytest.ini_options]\ntestpaths = [\"tests\"]\n[tool.ruff]\nline-length = 100\n",
        );
        dir.write("tests/test_app.py", "def test_ok():\n    assert True\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "pytest").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "pytest");
        assert_eq!(tool.test.as_ref().unwrap().certainty, Certainty::Stated);
        assert_eq!(tool.lint.as_ref().unwrap().command, "ruff check .");
        assert_eq!(tool.build.as_ref().unwrap().command, "python -m build");
    }
    {
        let dir = TempFolder::new("unittest");
        dir.write("app.py", "def add(a, b):\n    return a + b\n");
        dir.write("test_app.py", "import unittest\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "unittest").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "python -m unittest discover");
        assert_eq!(tool.test.as_ref().unwrap().certainty, Certainty::Usual);
    }
    {
        let dir = TempFolder::new("tox-nox");
        dir.write("tox.ini", "[tox]\nenvlist = py312\n");
        dir.write("noxfile.py", "import nox\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        assert!(report.build_tools.iter().any(|t| t.name == "tox" && t.test.as_ref().unwrap().command == "tox"));
        assert!(report.build_tools.iter().any(|t| t.name == "nox" && t.test.as_ref().unwrap().command == "nox"));
    }

    // 4. Go
    {
        let dir = TempFolder::new("go");
        dir.write("go.mod", "module example.com/demo\n\ngo 1.22\n");
        dir.write("main_test.go", "package main\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "go").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "go test ./...");
        assert_eq!(tool.lint.as_ref().unwrap().command, "go vet ./...");
        assert_eq!(tool.build.as_ref().unwrap().command, "go build ./...");
    }

    // 5. .NET
    {
        let dir = TempFolder::new("dotnet");
        dir.write("Demo.csproj", "<Project Sdk=\"Microsoft.NET.Sdk\"></Project>\n");
        dir.write("DemoTests.cs", "class DemoTests {}\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "dotnet").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "dotnet test");
        assert_eq!(tool.build.as_ref().unwrap().command, "dotnet build");
    }

    // 6. Java / Kotlin (Gradle & Maven)
    {
        let dir = TempFolder::new("gradle");
        dir.write("build.gradle.kts", "plugins { kotlin(\"jvm\") }\n");
        dir.write("gradlew", "#!/bin/sh\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "gradle").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "./gradlew test");
        assert_eq!(tool.lint.as_ref().unwrap().command, "./gradlew check");
        assert_eq!(tool.build.as_ref().unwrap().command, "./gradlew build");
    }
    {
        let dir = TempFolder::new("maven");
        dir.write("pom.xml", "<project></project>\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "maven").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "mvn test");
        assert_eq!(tool.lint.as_ref().unwrap().command, "mvn verify");
        assert_eq!(tool.build.as_ref().unwrap().command, "mvn package -DskipTests");
    }

    // 7. Swift (Package.swift and Xcode project)
    {
        let dir = TempFolder::new("swift-pkg");
        dir.write("Package.swift", "// swift-tools-version: 5.9\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "swift").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "swift test");
        assert_eq!(tool.build.as_ref().unwrap().command, "swift build");
    }
    {
        let dir = TempFolder::new("xcode");
        fs::create_dir_all(dir.path().join("Demo.xcodeproj")).unwrap();
        dir.write("Demo.xcodeproj/project.pbxproj", "// pbx\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "xcode").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "xcodebuild test");
        assert_eq!(tool.build.as_ref().unwrap().command, "xcodebuild build");
    }

    // 8. Make
    {
        let dir = TempFolder::new("make");
        dir.write("Makefile", "build:\n\techo build\nlint:\n\techo lint\ntest:\n\techo test\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "make").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "make test");
        assert_eq!(tool.test.as_ref().unwrap().certainty, Certainty::Stated);
        assert_eq!(tool.lint.as_ref().unwrap().command, "make lint");
        assert_eq!(tool.build.as_ref().unwrap().command, "make build");
    }

    // 9. Just
    {
        let dir = TempFolder::new("just");
        dir.write("justfile", "test:\n  echo test\ncheck:\n  echo check\nbuild:\n  echo build\n");
        let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
        let tool = report.build_tools.iter().find(|t| t.name == "just").unwrap();
        assert_eq!(tool.test.as_ref().unwrap().command, "just test");
        assert_eq!(tool.test.as_ref().unwrap().certainty, Certainty::Stated);
        assert_eq!(tool.lint.as_ref().unwrap().command, "just check");
        assert_eq!(tool.build.as_ref().unwrap().command, "just build");
    }
}

#[test]
fn two_languages_respects_gitignore_and_skips_build_dirs() {
    let dir = TempFolder::new("two-langs");
    dir.write(".gitignore", "ignored_dir/\n*.gen.rs\n");
    dir.write("src/lib.rs", "fn a() {}\nfn b() {}\nfn c() {}\n");
    dir.write("src/skip.gen.rs", "fn generated() {}\n");
    dir.write("web/app.ts", "const x = 1;\nconst y = 2;\n");
    dir.write("ignored_dir/huge.py", "x = 1\ny = 2\nz = 3\n");
    dir.write("node_modules/pkg/index.js", "module.exports = {};\n");
    dir.write("target/debug/out.rs", "fn out() {}\n");
    dir.write("AGENTS.md", "# Rules\nBe careful.\n");
    dir.write("web/CLAUDE.md", "# Web rules\n");

    let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    let names: Vec<&str> = report.languages.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, vec!["Rust", "TypeScript"]);
    assert_eq!(report.languages[0].files, 1);
    assert_eq!(report.languages[0].lines, 3);
    assert_eq!(report.languages[1].files, 1);
    assert_eq!(report.languages[1].lines, 2);

    let rule_paths: Vec<&str> = report.agent_rules.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(rule_paths, vec!["AGENTS.md", "web/CLAUDE.md"]);
}

#[test]
fn gate_script_and_ci_preferred_over_usual_commands() {
    // Gate script beats CI and cargo
    let dir = TempFolder::new("gate-pref");
    dir.write("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
    dir.write("gates/run.sh", "#!/bin/sh\necho ok\n");
    dir.write(
        ".github/workflows/ci.yml",
        "name: CI\njobs:\n  test:\n    steps:\n      - run: cargo test --locked\n",
    );
    let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    assert_eq!(report.proposed_check.commands, vec!["gates/run.sh"]);
    assert!(report.proposed_check.reason.contains("gates/run.sh"));
    assert_eq!(report.ci_files.len(), 1);
    assert_eq!(report.ci_files[0].commands, vec!["cargo test --locked"]);

    // CI workflow beats usual cargo commands when no gate script exists
    let dir_ci = TempFolder::new("ci-pref");
    dir_ci.write("Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n");
    dir_ci.write(
        ".github/workflows/ci.yml",
        "name: CI\njobs:\n  check:\n    steps:\n      - name: Lint\n        run: |\n          cargo fmt --check\n          cargo test --workspace\n",
    );
    let report_ci = look_with_options(dir_ci.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    assert_eq!(
        report_ci.proposed_check.commands,
        vec!["cargo fmt --check", "cargo test --workspace"]
    );
    assert!(report_ci.proposed_check.reason.contains(".github/workflows/ci.yml"));
}

#[test]
fn secret_files_and_patterns_never_leak_contents() {
    let dir = TempFolder::new("secrets");
    let env_secret = "SUPER_SECRET_ENV_VALUE_987654321";
    // Assemble the token dynamically so this test file itself never trips `wb scan .`.
    let api_token = format!("{}{}{}", "sk-", "or-v1-", "abcdef0123456789abcdef0123456789");

    dir.write(".env", &format!("API_KEY={env_secret}\n"));
    dir.write("src/config.txt", &format!("token = \"{api_token}\"\n"));

    let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    assert!(report
        .risks
        .iter()
        .any(|r| r.kind == RiskKind::SecretFile && r.evidence.contains(&".env".to_string())));
    assert!(report.risks.iter().any(|r| {
        r.kind == RiskKind::SecretPattern && r.evidence.contains(&"src/config.txt".to_string())
    }));

    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains(env_secret), "JSON must not contain .env content");
    assert!(!json.contains(&api_token), "JSON must not contain matched token");
}

#[cfg(unix)]
#[test]
fn symlink_outside_folder_is_not_followed() {
    use std::os::unix::fs::symlink;

    let outside = TempFolder::new("outside");
    let outside_secret = "OUTSIDE_SECRET_DO_NOT_READ_424242";
    outside.write("secret.txt", outside_secret);
    outside.write("nested/code.py", "print('outside')\n");

    let dir = TempFolder::new("symlink-target");
    dir.write("src/main.rs", "fn main() {}\n");
    symlink(outside.path().join("secret.txt"), dir.path().join("link.txt")).unwrap();
    symlink(outside.path().join("nested"), dir.path().join("linked_dir")).unwrap();

    let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    let json = serde_json::to_string(&report).unwrap();
    assert!(!json.contains(outside_secret));
    assert!(!json.contains("link.txt"));
    assert!(!json.contains("linked_dir"));
    assert!(!report.languages.iter().any(|l| l.name == "Python"));
}

#[test]
fn hooks_and_scripts_are_never_executed() {
    let dir = TempFolder::new("no-exec");
    let sentinel = dir.path().join("RAN_SENTINEL");
    let script = format!("#!/bin/sh\necho ran > {}\n", sentinel.display());

    dir.write("gates/run.sh", &script);
    dir.write("Makefile", &format!("test:\n\techo ran > {}\n", sentinel.display()));
    dir.write("src/lib.rs", "pub fn x() {}\n");

    run_git(dir.path(), &["init", "-b", "main"]);
    run_git(dir.path(), &["add", "."]);
    run_git(dir.path(), &["commit", "-m", "initial"]);

    // Plant git hooks that would create a sentinel if any git hook ran.
    let hooks_dir = dir.path().join(".git/hooks");
    fs::create_dir_all(&hooks_dir).unwrap();
    for hook in ["post-checkout", "pre-commit", "fsmonitor-watchman"] {
        let hook_path = hooks_dir.join(hook);
        fs::write(&hook_path, &script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&hook_path, fs::Permissions::from_mode(0o755));
        }
    }

    let report = look(dir.path()).unwrap();
    assert!(report.git.is_repo);
    assert!(!sentinel.exists(), "looking must never execute any hook or script");
}

#[test]
fn file_and_time_limits_report_unvisited_paths() {
    let dir = TempFolder::new("limits");
    for i in 0..10 {
        dir.write(&format!("f{i:02}.rs"), "fn f() {}\n");
    }

    let file_limited = look_with_options(
        dir.path(),
        &LookOptions {
            max_files: 3,
            ..LookOptions::default()
        },
        &NoGitRunner,
    )
    .unwrap();
    assert!(file_limited.limits.hit);
    assert_eq!(file_limited.limits.files_seen, 3);
    assert!(!file_limited.limits.not_looked_at.is_empty());

    let time_limited = look_with_options(
        dir.path(),
        &LookOptions {
            max_duration: Duration::ZERO,
            ..LookOptions::default()
        },
        &NoGitRunner,
    )
    .unwrap();
    assert!(time_limited.limits.hit);
    assert!(!time_limited.limits.not_looked_at.is_empty());
}

#[test]
fn git_states_no_git_dirty_tree_and_remote_password_stripped() {
    // 1. No git
    let no_git = TempFolder::new("no-git");
    no_git.write("hello.rs", "fn main() {}\n");
    let r1 = look_with_options(no_git.path(), &LookOptions::default(), &RealGitRunner).unwrap();
    assert!(!r1.git.is_repo);
    assert!(r1.git.branch.is_none());
    assert!(r1.git.clean.is_none());
    assert!(!r1.git.has_remote);

    // 2. Dirty tree + remote with password
    let repo = TempFolder::new("dirty-remote");
    repo.write("hello.rs", "fn main() {}\n");
    run_git(repo.path(), &["init", "-b", "main"]);
    run_git(repo.path(), &["add", "."]);
    run_git(repo.path(), &["commit", "-m", "init"]);
    run_git(
        repo.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://demo-user:demo-secret-pass@example.com/org/demo-repo.git",
        ],
    );
    // Make working tree dirty
    repo.write("untracked.rs", "fn dirty() {}\n");

    let r2 = look(repo.path()).unwrap();
    assert!(r2.git.is_repo);
    assert_eq!(r2.git.branch.as_deref(), Some("main"));
    assert_eq!(r2.git.clean, Some(false));
    assert_eq!(r2.git.commits, Some(1));
    assert!(r2.git.has_remote);
    assert_eq!(r2.git.remote_hosts, vec!["example.com"]);

    let json = serde_json::to_string(&r2).unwrap();
    assert!(!json.contains("demo-user"));
    assert!(!json.contains("demo-secret-pass"));
}

#[test]
fn extract_remote_host_handles_url_variants() {
    assert_eq!(
        extract_remote_host("https://user:pass@example.com:8443/org/repo.git").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        extract_remote_host("git@example.com:org/repo.git").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        extract_remote_host("ssh://git@example.com:22/org/repo.git").as_deref(),
        Some("example.com")
    );
    assert_eq!(extract_remote_host("/local/path/repo"), None);
    assert_eq!(extract_remote_host("file:///local/path/repo"), None);
}

#[test]
fn detects_large_files_submodules_no_tests_and_missing_folder() {
    let dir = TempFolder::new("risks");
    dir.write(".gitmodules", "[submodule \"sub\"]\n\tpath = sub\n");
    dir.write("big.bin", &"a".repeat(2048));

    let report = look_with_options(
        dir.path(),
        &LookOptions {
            large_file_bytes: 1024,
            ..LookOptions::default()
        },
        &NoGitRunner,
    )
    .unwrap();
    assert!(report.risks.iter().any(|r| r.kind == RiskKind::Submodule));
    assert!(report.risks.iter().any(|r| r.kind == RiskKind::LargeFile));
    assert!(report.risks.iter().any(|r| r.kind == RiskKind::NoTestsFound));

    let missing = dir.path().join("does-not-exist");
    assert!(matches!(look(&missing), Err(LookError::NotFound(_))));
}

#[test]
fn respects_git_info_exclude_for_folders_and_largest_files() {
    let dir = TempFolder::new("git-info-exclude");
    dir.write(".git/info/exclude", "# local excludes\nscratch/\n*.dump\n");
    dir.write("src/lib.rs", "pub fn ok() -> usize { 1 }\n");
    dir.write("scratch/huge.rs", &"x".repeat(50_000));
    dir.write("local.dump", &"y".repeat(40_000));

    let report = look_with_options(dir.path(), &LookOptions::default(), &NoGitRunner).unwrap();
    assert_eq!(report.size.files, 1, "only src/lib.rs should be counted");
    assert!(
        !report
            .size
            .largest_files
            .iter()
            .any(|f| f.path.contains("scratch") || f.path.ends_with(".dump")),
        "excluded files must not appear in largest_files: {:?}",
        report.size.largest_files
    );
    assert_eq!(report.size.largest_files.len(), 1);
    assert_eq!(report.size.largest_files[0].path, "src/lib.rs");
}

#[test]
fn inspect_agent_files_identifies_each_agents_instruction_files() {
    let empty = TempFolder::new("agents-empty");
    let empty_report = eva_lookaround::inspect_agent_files(empty.path());
    assert!(
        empty_report.agents_with_instructions.is_empty(),
        "empty folder should have no agents with instructions: {:?}",
        empty_report.agents_with_instructions
    );
    assert!(
        empty_report.agents.iter().all(|g| g.files.is_empty()),
        "empty folder should have no files in any agent group"
    );

    let dir = TempFolder::new("agents-populated");
    dir.write("AGENTS.md", "# Shared repo instructions\n");
    dir.write("CLAUDE.md", "# Claude instructions\n");
    dir.write(".claude/settings.json", "{}\n");
    dir.write(".cursorrules", "Be concise.\n");
    dir.write(".cursor/rules/style.mdc", "Use Rust.\n");
    dir.write(".github/copilot-instructions.md", "Keep diffs small.\n");
    dir.write(".workbench-cli/policy.toml", "mode = \"safe\"\n");
    dir.write(".omp/config.toml", "model = \"default\"\n");
    dir.write("GEMINI.md", "# Gemini instructions\n");

    let report = eva_lookaround::inspect_agent_files(dir.path());
    let files_for = |agent: &str| -> Vec<String> {
        report
            .agents
            .iter()
            .find(|g| g.agent == agent)
            .map(|g| g.files.iter().map(|f| f.path.clone()).collect())
            .unwrap_or_default()
    };

    assert_eq!(
        files_for("Claude Code"),
        vec![".claude/settings.json".to_string(), "CLAUDE.md".to_string()]
    );
    assert_eq!(files_for("Codex"), vec!["AGENTS.md".to_string()]);
    assert_eq!(files_for("Eva"), vec!["AGENTS.md".to_string()]);
    assert_eq!(
        files_for("OMP / Pi"),
        vec![".omp/config.toml".to_string(), "AGENTS.md".to_string()]
    );
    assert_eq!(
        files_for("Cursor"),
        vec![".cursor/rules/style.mdc".to_string(), ".cursorrules".to_string()]
    );
    assert_eq!(
        files_for("GitHub Copilot"),
        vec![".github/copilot-instructions.md".to_string()]
    );
    assert_eq!(
        files_for("Workbench CLI"),
        vec![".workbench-cli/policy.toml".to_string(), "AGENTS.md".to_string()]
    );
    assert_eq!(
        files_for("Antigravity / Gemini CLI"),
        vec!["GEMINI.md".to_string()]
    );
    for expected in [
        "Claude Code",
        "Codex",
        "OMP / Pi",
        "Antigravity / Gemini CLI",
        "Cursor",
        "GitHub Copilot",
        "Workbench CLI",
        "Eva",
    ] {
        assert!(
            report.agents_with_instructions.iter().any(|a| a == expected),
            "expected {expected} in agents_with_instructions: {:?}",
            report.agents_with_instructions
        );
    }
}

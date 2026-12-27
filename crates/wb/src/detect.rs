//! Deterministic multi-language verification command auto-detection.

use std::fs;
use std::path::Path;

#[cfg(windows)]
const PYTHON_BIN: &str = "python";
#[cfg(not(windows))]
const PYTHON_BIN: &str = "python3";

/// Detects a verification / test command for `repo_dir` in deterministic priority order:
///
/// 1. Executable `gates/run.sh` -> `./gates/run.sh`
/// 2. `Cargo.toml` -> `cargo test --workspace`
/// 3. `package.json` with a non-placeholder `"test"` script -> `npm test`
/// 4. Python: `pyproject.toml`, `pytest.ini`, or `tests/` with `*.py` -> `pytest` when `pytest`
///    is installed; otherwise `python3 -m unittest discover` (on Windows `python -m unittest discover`;
///    with `-s tests` for `tests/`) only when Python is installed and a discoverable `test*.py`
///    file in the root or `tests/` imports `unittest`
/// 5. `go.mod` -> `go test ./...`
/// 6. `pom.xml` -> `mvn -q test`
/// 7. `build.gradle` / `build.gradle.kts` -> `./gradlew test` (if executable) else `gradle test`
/// 8. `Package.swift` -> `swift test`
/// 9. `Makefile` containing a `test:` target -> `make test`
pub fn detect_verify_command(repo_dir: &Path) -> Option<String> {
    detect_verify_command_with(repo_dir, |bin| crate::harnesses::resolve_bin(bin).is_some())
}

fn detect_verify_command_with(
    repo_dir: &Path,
    has_bin: impl Fn(&str) -> bool,
) -> Option<String> {
    if is_executable_file(&repo_dir.join("gates").join("run.sh")) {
        return Some("./gates/run.sh".into());
    }
    if repo_dir.join("Cargo.toml").is_file() {
        return Some("cargo test --workspace".into());
    }
    if has_real_npm_test_script(&repo_dir.join("package.json")) {
        return Some("npm test".into());
    }
    if let Some(cmd) = detect_python_verify_command(repo_dir, &has_bin) {
        return Some(cmd);
    }
    if repo_dir.join("go.mod").is_file() {
        return Some("go test ./...".into());
    }
    if repo_dir.join("pom.xml").is_file() {
        return Some("mvn -q test".into());
    }
    if repo_dir.join("build.gradle").is_file() || repo_dir.join("build.gradle.kts").is_file() {
        if is_executable_file(&repo_dir.join("gradlew")) {
            return Some("./gradlew test".into());
        }
        return Some("gradle test".into());
    }
    if repo_dir.join("Package.swift").is_file() {
        return Some("swift test".into());
    }
    if makefile_has_test_target(&repo_dir.join("Makefile")) {
        return Some("make test".into());
    }
    None
}

fn detect_python_verify_command(
    repo_dir: &Path,
    has_bin: &impl Fn(&str) -> bool,
) -> Option<String> {
    let has_python_project = repo_dir.join("pyproject.toml").is_file()
        || repo_dir.join("pytest.ini").is_file()
        || dir_contains_py_file(&repo_dir.join("tests"), 4);
    if has_bin("pytest") {
        return has_python_project.then(|| "pytest".into());
    }
    detect_unittest_command(repo_dir).filter(|_| has_bin(PYTHON_BIN))
}

fn detect_unittest_command(repo_dir: &Path) -> Option<String> {
    let in_root = dir_contains_unittest_file(repo_dir, 0);
    let tests_dir = repo_dir.join("tests");
    let in_tests = dir_contains_unittest_file(&tests_dir, 4);
    if in_root && (!in_tests || tests_dir.join("__init__.py").is_file()) {
        Some(format!("{PYTHON_BIN} -m unittest discover"))
    } else if in_tests {
        Some(format!("{PYTHON_BIN} -m unittest discover -s tests"))
    } else {
        None
    }
}

fn dir_contains_unittest_file(dir: &Path, max_depth: usize) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            let matches_pattern = p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("test") && n.ends_with(".py"));
            if matches_pattern && file_imports_unittest(&p) {
                return true;
            }
        } else if max_depth > 0
            && p.is_dir()
            // `unittest discover` only recurses into subpackages containing `__init__.py`.
            && p.join("__init__.py").is_file()
            && dir_contains_unittest_file(&p, max_depth - 1)
        {
            return true;
        }
    }
    false
}

fn file_imports_unittest(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    raw.lines().any(line_imports_unittest)
}

fn line_imports_unittest(line: &str) -> bool {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return false;
    }
    let code = trimmed.split('#').next().unwrap_or(trimmed).trim();
    if let Some(rest) = code
        .strip_prefix("import ")
        .or_else(|| code.strip_prefix("import\t"))
    {
        return rest
            .split(',')
            .any(|item| item.split_whitespace().next() == Some("unittest"));
    }
    if let Some(rest) = code
        .strip_prefix("from ")
        .or_else(|| code.strip_prefix("from\t"))
    {
        let mut parts = rest.split_whitespace();
        let Some(module) = parts.next() else {
            return false;
        };
        if parts.next() != Some("import") {
            return false;
        }
        if module == "unittest.case" {
            return true;
        }
        if module == "unittest" {
            let imported: String = parts.collect::<Vec<_>>().join(" ");
            let imported = imported.trim().trim_start_matches('(').trim_end_matches(')');
            // Pytest files often import only `mock` from `unittest`; ignore that.
            return imported.split(',').any(|item| {
                let name = item.split_whitespace().next().unwrap_or("");
                !name.is_empty() && name != "mock"
            });
        }
    }
    false
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn has_real_npm_test_script(package_json: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(package_json) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    let Some(script) = val
        .get("scripts")
        .and_then(|s| s.get("test"))
        .and_then(|t| t.as_str())
    else {
        return false;
    };
    let trimmed = script.trim();
    if trimmed.is_empty() {
        return false;
    }
    !trimmed.to_ascii_lowercase().contains("no test specified")
}

fn dir_contains_py_file(dir: &Path, max_depth: usize) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if p.extension().and_then(|e| e.to_str()) == Some("py") {
                return true;
            }
        } else if max_depth > 0 && p.is_dir() && dir_contains_py_file(&p, max_depth - 1) {
            return true;
        }
    }
    false
}

fn makefile_has_test_target(makefile: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(makefile) else {
        return false;
    };
    for line in raw.lines() {
        if line.starts_with('#') || line.starts_with(char::is_whitespace) {
            continue;
        }
        if let Some(after) = line.strip_prefix("test") {
            let rest = after.trim_start_matches([' ', '\t']);
            if rest.starts_with(':') && !rest.starts_with(":=") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wb-detect-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn set_executable(path: &Path, exec: bool) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if exec { 0o755 } else { 0o644 };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = (path, exec);
    }

    #[test]
    fn detects_executable_gates_run_sh_with_highest_priority() {
        let dir = temp_dir("gates");
        fs::create_dir_all(dir.join("gates")).unwrap();
        let script = dir.join("gates/run.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        set_executable(&script, true);
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        assert_eq!(detect_verify_command(&dir).as_deref(), Some("./gates/run.sh"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_non_executable_gates_run_sh() {
        let dir = temp_dir("gates-nonexec");
        fs::create_dir_all(dir.join("gates")).unwrap();
        let script = dir.join("gates/run.sh");
        fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
        set_executable(&script, false);
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();

        #[cfg(unix)]
        assert_eq!(
            detect_verify_command(&dir).as_deref(),
            Some("cargo test --workspace")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_rust_cargo_toml() {
        let dir = temp_dir("rust");
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        assert_eq!(
            detect_verify_command(&dir).as_deref(),
            Some("cargo test --workspace")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_node_package_json_real_vs_placeholder_test_script() {
        let dir = temp_dir("node-placeholder");
        fs::write(
            dir.join("package.json"),
            r#"{"name":"demo","scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#,
        )
        .unwrap();
        assert_eq!(detect_verify_command(&dir), None);

        fs::write(
            dir.join("package.json"),
            r#"{"name":"demo","scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("npm test"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_python_pyproject_pytest_ini_and_tests_dir() {
        let with_pytest = |bin: &str| bin == "pytest" || bin == PYTHON_BIN;

        let d1 = temp_dir("py-pyproject");
        fs::write(d1.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        assert_eq!(detect_verify_command_with(&d1, with_pytest).as_deref(), Some("pytest"));
        let _ = fs::remove_dir_all(&d1);

        let d2 = temp_dir("py-ini");
        fs::write(d2.join("pytest.ini"), "[pytest]\n").unwrap();
        assert_eq!(detect_verify_command_with(&d2, with_pytest).as_deref(), Some("pytest"));
        let _ = fs::remove_dir_all(&d2);

        let d3 = temp_dir("py-tests-dir");
        fs::create_dir_all(d3.join("tests")).unwrap();
        fs::write(d3.join("tests/README.md"), "no py yet\n").unwrap();
        assert_eq!(detect_verify_command_with(&d3, with_pytest), None);
        fs::write(d3.join("tests/test_app.py"), "def test_ok(): assert True\n").unwrap();
        assert_eq!(detect_verify_command_with(&d3, with_pytest).as_deref(), Some("pytest"));
        let _ = fs::remove_dir_all(&d3);
    }

    #[test]
    fn falls_back_to_unittest_only_when_pytest_is_missing_and_discover_would_find_unittest_tests() {
        let only_python = |bin: &str| bin == PYTHON_BIN;
        let with_pytest = |bin: &str| bin == "pytest" || bin == PYTHON_BIN;
        let no_tools = |_: &str| false;

        // 1. pytest-only tests without pytest installed -> guess nothing.
        let d_pytest = temp_dir("py-no-pytest");
        fs::write(d_pytest.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        fs::create_dir_all(d_pytest.join("tests")).unwrap();
        fs::write(
            d_pytest.join("tests/test_app.py"),
            "from unittest.mock import patch\ndef test_ok(): assert True\n",
        )
        .unwrap();
        assert_eq!(detect_verify_command_with(&d_pytest, only_python), None);
        assert_eq!(detect_verify_command_with(&d_pytest, with_pytest).as_deref(), Some("pytest"));
        let _ = fs::remove_dir_all(&d_pytest);

        // 2. unittest tests in tests/ -> `-s tests` when pytest is absent; `pytest` when present.
        let d_tests = temp_dir("py-unittest-tests");
        fs::create_dir_all(d_tests.join("tests")).unwrap();
        fs::write(
            d_tests.join("tests/test_math.py"),
            "import unittest\nclass T(unittest.TestCase):\n    def test_one(self): pass\n",
        )
        .unwrap();
        let expected_tests = format!("{PYTHON_BIN} -m unittest discover -s tests");
        assert_eq!(
            detect_verify_command_with(&d_tests, only_python).as_deref(),
            Some(expected_tests.as_str())
        );
        assert_eq!(detect_verify_command_with(&d_tests, with_pytest).as_deref(), Some("pytest"));
        assert_eq!(detect_verify_command_with(&d_tests, no_tools), None);
        let _ = fs::remove_dir_all(&d_tests);

        // 3. unittest tests in root -> plain `discover` (no `-s tests`).
        let d_root = temp_dir("py-unittest-root");
        fs::write(d_root.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        fs::write(
            d_root.join("test_root.py"),
            "from unittest import TestCase\nclass T(TestCase):\n    def test_one(self): pass\n",
        )
        .unwrap();
        let expected_root = format!("{PYTHON_BIN} -m unittest discover");
        assert_eq!(
            detect_verify_command_with(&d_root, only_python).as_deref(),
            Some(expected_root.as_str())
        );
        assert_eq!(detect_verify_command_with(&d_root, with_pytest).as_deref(), Some("pytest"));
        let _ = fs::remove_dir_all(&d_root);

        // 4. Non-discoverable filename (check_math.py) or non-package subdir -> guess nothing.
        let d_hidden = temp_dir("py-unittest-hidden");
        fs::create_dir_all(d_hidden.join("tests/sub")).unwrap();
        fs::write(d_hidden.join("tests/check_math.py"), "import unittest\n").unwrap();
        fs::write(d_hidden.join("tests/sub/test_nested.py"), "import unittest\n").unwrap();
        assert_eq!(detect_verify_command_with(&d_hidden, only_python), None);
        // Once tests/sub/ is a package, `unittest discover -s tests` finds it.
        fs::write(d_hidden.join("tests/sub/__init__.py"), "").unwrap();
        assert_eq!(
            detect_verify_command_with(&d_hidden, only_python).as_deref(),
            Some(expected_tests.as_str())
        );
        let _ = fs::remove_dir_all(&d_hidden);
    }

    #[test]
    fn detects_go_mod() {
        let dir = temp_dir("go");
        fs::write(dir.join("go.mod"), "module example.com/demo\n").unwrap();
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("go test ./..."));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_maven_pom_xml() {
        let dir = temp_dir("maven");
        fs::write(dir.join("pom.xml"), "<project></project>\n").unwrap();
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("mvn -q test"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_gradle_with_and_without_executable_wrapper() {
        let dir = temp_dir("gradle");
        fs::write(dir.join("build.gradle.kts"), "plugins {}\n").unwrap();
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("gradle test"));

        let wrapper = dir.join("gradlew");
        fs::write(&wrapper, "#!/bin/sh\nexit 0\n").unwrap();
        set_executable(&wrapper, false);
        #[cfg(unix)]
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("gradle test"));

        set_executable(&wrapper, true);
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("./gradlew test"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_swift_package() {
        let dir = temp_dir("swift");
        fs::write(dir.join("Package.swift"), "// swift-tools-version:5.9\n").unwrap();
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("swift test"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_makefile_with_test_target_and_ignores_without() {
        let dir = temp_dir("makefile");
        fs::write(dir.join("Makefile"), "build:\n\techo build\ntest := foo\n").unwrap();
        assert_eq!(detect_verify_command(&dir), None);

        fs::write(dir.join("Makefile"), "build:\n\techo build\ntest:\n\techo ok\n").unwrap();
        assert_eq!(detect_verify_command(&dir).as_deref(), Some("make test"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn returns_none_for_empty_repo() {
        let dir = temp_dir("empty");
        assert_eq!(detect_verify_command(&dir), None);
        let _ = fs::remove_dir_all(&dir);
    }
}

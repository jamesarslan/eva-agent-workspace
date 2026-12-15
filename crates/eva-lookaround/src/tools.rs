//! Build-tool detection, CI `run` command extraction, gate-script detection,
//! and proposed verification check synthesis.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::types::{BuildTool, Certainty, CheckCommand, CiFile, ProposedCheck};

const GATE_SCRIPT_CANDIDATES: &[&str] = &[
    "gates/run.sh",
    "scripts/gate.sh",
    "gate.sh",
    "scripts/check.sh",
    "check.sh",
];

/// Detect build tools and their test/lint/build commands from the walked files.
pub fn detect_build_tools(
    all_files: &[String],
    special_dirs: &[String],
    file_heads: &BTreeMap<String, String>,
) -> Vec<BuildTool> {
    let mut tools = Vec::new();

    if let Some(tool) = detect_cargo(all_files) {
        tools.push(tool);
    }
    if let Some(tool) = detect_js_ts(all_files, file_heads) {
        tools.push(tool);
    }
    tools.extend(detect_python(all_files, file_heads));
    if let Some(tool) = detect_go(all_files) {
        tools.push(tool);
    }
    if let Some(tool) = detect_dotnet(all_files) {
        tools.push(tool);
    }
    if let Some(tool) = detect_gradle(all_files) {
        tools.push(tool);
    }
    if let Some(tool) = detect_maven(all_files) {
        tools.push(tool);
    }
    if let Some(tool) = detect_swift(all_files, special_dirs) {
        tools.push(tool);
    }
    if let Some(tool) = detect_make(all_files, file_heads) {
        tools.push(tool);
    }
    if let Some(tool) = detect_just(all_files, file_heads) {
        tools.push(tool);
    }

    tools
}

fn find_root_or_any(all_files: &[String], target_lower: &str) -> Option<String> {
    if let Some(exact) = all_files
        .iter()
        .find(|p| p.to_ascii_lowercase() == target_lower)
    {
        return Some(exact.clone());
    }
    all_files
        .iter()
        .find(|p| {
            Path::new(p)
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(target_lower))
                .unwrap_or(false)
        })
        .cloned()
}

fn cmd(command: impl Into<String>, certainty: Certainty, evidence: Vec<String>) -> CheckCommand {
    CheckCommand {
        command: command.into(),
        certainty,
        evidence,
    }
}

fn detect_cargo(all_files: &[String]) -> Option<BuildTool> {
    let manifest = find_root_or_any(all_files, "cargo.toml")?;
    let ev = vec![manifest];
    Some(BuildTool {
        name: "cargo".to_string(),
        test: Some(cmd("cargo test", Certainty::Usual, ev.clone())),
        lint: Some(cmd(
            "cargo clippy --all-targets",
            Certainty::Usual,
            ev.clone(),
        )),
        build: Some(cmd("cargo build", Certainty::Usual, ev.clone())),
        evidence: ev,
    })
}

fn detect_js_ts(
    all_files: &[String],
    file_heads: &BTreeMap<String, String>,
) -> Option<BuildTool> {
    let pkg_path = find_root_or_any(all_files, "package.json")?;
    let mut evidence = vec![pkg_path.clone()];

    let parsed: Option<serde_json::Value> = file_heads
        .get(&pkg_path)
        .and_then(|s| serde_json::from_str(s).ok());

    let pm = if let Some(lock) = find_root_or_any(all_files, "pnpm-lock.yaml") {
        evidence.push(lock);
        "pnpm"
    } else if let Some(lock) = find_root_or_any(all_files, "yarn.lock") {
        evidence.push(lock);
        "yarn"
    } else if let Some(lock) = find_root_or_any(all_files, "bun.lock")
        .or_else(|| find_root_or_any(all_files, "bun.lockb"))
    {
        evidence.push(lock);
        "bun"
    } else if let Some(lock) = find_root_or_any(all_files, "package-lock.json") {
        evidence.push(lock);
        "npm"
    } else if let Some(pm_field) = parsed
        .as_ref()
        .and_then(|v| v.get("packageManager"))
        .and_then(|v| v.as_str())
    {
        if pm_field.starts_with("pnpm") {
            "pnpm"
        } else if pm_field.starts_with("yarn") {
            "yarn"
        } else if pm_field.starts_with("bun") {
            "bun"
        } else {
            "npm"
        }
    } else {
        "npm"
    };

    let scripts = parsed
        .as_ref()
        .and_then(|v| v.get("scripts"))
        .and_then(|v| v.as_object());

    let run_script = |script_name: &str| -> String {
        if script_name == "test" {
            format!("{pm} test")
        } else {
            format!("{pm} run {script_name}")
        }
    };

    let test = scripts.and_then(|s| {
        if s.contains_key("test") {
            Some(cmd(run_script("test"), Certainty::Stated, evidence.clone()))
        } else {
            None
        }
    });

    let lint = scripts.and_then(|s| {
        for key in ["lint", "typecheck", "check"] {
            if s.contains_key(key) {
                return Some(cmd(run_script(key), Certainty::Stated, evidence.clone()));
            }
        }
        None
    });

    let build = scripts.and_then(|s| {
        if s.contains_key("build") {
            Some(cmd(
                run_script("build"),
                Certainty::Stated,
                evidence.clone(),
            ))
        } else {
            None
        }
    });

    Some(BuildTool {
        name: pm.to_string(),
        test,
        lint,
        build,
        evidence,
    })
}

fn detect_python(
    all_files: &[String],
    file_heads: &BTreeMap<String, String>,
) -> Vec<BuildTool> {
    let pyproject = find_root_or_any(all_files, "pyproject.toml");
    let pytest_ini = find_root_or_any(all_files, "pytest.ini");
    let tox_ini = find_root_or_any(all_files, "tox.ini");
    let noxfile = find_root_or_any(all_files, "noxfile.py");
    let setup_cfg = find_root_or_any(all_files, "setup.cfg");
    let setup_py = find_root_or_any(all_files, "setup.py");
    let reqs = find_root_or_any(all_files, "requirements.txt");
    // A standalone generator or helper (for example a Blender scene) is
    // not evidence of a test suite. Match unittest discovery's test*.py.
    let unittest_file = all_files.iter().find(|p| {
        Path::new(p)
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("test") && n.ends_with(".py"))
    });

    if pyproject.is_none()
        && pytest_ini.is_none()
        && tox_ini.is_none()
        && noxfile.is_none()
        && setup_cfg.is_none()
        && setup_py.is_none()
        && reqs.is_none()
        && unittest_file.is_none()
    {
        return Vec::new();
    }

    let pyproject_text = pyproject
        .as_ref()
        .and_then(|p| file_heads.get(p))
        .map(String::as_str)
        .unwrap_or("");
    let pyproject_toml: Option<toml::Value> = if pyproject_text.is_empty() {
        None
    } else {
        toml::from_str(pyproject_text).ok()
    };

    let has_tool = |name: &str| -> bool {
        pyproject_toml
            .as_ref()
            .and_then(|v| v.get("tool"))
            .and_then(|v| v.get(name))
            .is_some()
    };

    let has_build_system = pyproject_toml
        .as_ref()
        .and_then(|v| v.get("build-system"))
        .is_some();

    let py_lint = if has_tool("ruff") || find_root_or_any(all_files, "ruff.toml").is_some() {
        let mut ev = Vec::new();
        if let Some(p) = &pyproject {
            if has_tool("ruff") {
                ev.push(p.clone());
            }
        }
        if let Some(r) = find_root_or_any(all_files, "ruff.toml") {
            ev.push(r);
        }
        Some(cmd("ruff check .", Certainty::Stated, ev))
    } else if has_tool("mypy") {
        let ev = pyproject.clone().into_iter().collect();
        Some(cmd("mypy .", Certainty::Stated, ev))
    } else if find_root_or_any(all_files, ".flake8").is_some() {
        let ev = find_root_or_any(all_files, ".flake8").into_iter().collect();
        Some(cmd("flake8", Certainty::Stated, ev))
    } else {
        None
    };

    let py_build = if has_build_system {
        let ev = pyproject.clone().into_iter().collect();
        Some(cmd("python -m build", Certainty::Usual, ev))
    } else {
        None
    };

    let mut tools = Vec::new();

    // tox
    let has_tox = tox_ini.is_some() || has_tool("tox");
    if has_tox {
        let mut ev = Vec::new();
        if let Some(p) = &tox_ini {
            ev.push(p.clone());
        }
        if has_tool("tox") {
            if let Some(p) = &pyproject {
                ev.push(p.clone());
            }
        }
        tools.push(BuildTool {
            name: "tox".to_string(),
            test: Some(cmd("tox", Certainty::Stated, ev.clone())),
            lint: py_lint.clone(),
            build: py_build.clone(),
            evidence: ev,
        });
    }

    // nox
    if let Some(nf) = &noxfile {
        let ev = vec![nf.clone()];
        tools.push(BuildTool {
            name: "nox".to_string(),
            test: Some(cmd("nox", Certainty::Stated, ev.clone())),
            lint: py_lint.clone(),
            build: py_build.clone(),
            evidence: ev,
        });
    }

    // pytest
    let setup_cfg_has_pytest = setup_cfg
        .as_ref()
        .and_then(|p| file_heads.get(p))
        .map(|s| s.contains("[tool:pytest]"))
        .unwrap_or(false);
    let reqs_has_pytest = reqs
        .as_ref()
        .and_then(|p| file_heads.get(p))
        .map(|s| s.to_ascii_lowercase().contains("pytest"))
        .unwrap_or(false);
    let pyproject_mentions_pytest =
        has_tool("pytest") || pyproject_text.to_ascii_lowercase().contains("pytest");

    let pytest_stated = pytest_ini.is_some() || has_tool("pytest") || setup_cfg_has_pytest;
    if pytest_stated || pyproject_mentions_pytest || reqs_has_pytest {
        let mut ev = Vec::new();
        if let Some(p) = &pytest_ini {
            ev.push(p.clone());
        }
        if let Some(p) = &pyproject {
            if pyproject_mentions_pytest {
                ev.push(p.clone());
            }
        }
        if let Some(p) = &setup_cfg {
            if setup_cfg_has_pytest {
                ev.push(p.clone());
            }
        }
        if let Some(p) = &reqs {
            if reqs_has_pytest {
                ev.push(p.clone());
            }
        }
        let certainty = if pytest_stated {
            Certainty::Stated
        } else {
            Certainty::Usual
        };
        tools.push(BuildTool {
            name: "pytest".to_string(),
            test: Some(cmd("pytest", certainty, ev.clone())),
            lint: py_lint.clone(),
            build: py_build.clone(),
            evidence: ev,
        });
    }

    // unittest fallback when Python project exists with no tox/nox/pytest
    if tools.is_empty() {
        let mut ev = Vec::new();
        for cand in [&pyproject, &setup_cfg, &setup_py, &reqs] {
            if let Some(p) = cand {
                ev.push(p.clone());
            }
        }
        if ev.is_empty() {
            if let Some(test) = unittest_file {
                ev.push(test.clone());
            }
        }
        tools.push(BuildTool {
            name: "unittest".to_string(),
            test: Some(cmd(
                "python -m unittest discover",
                Certainty::Usual,
                ev.clone(),
            )),
            lint: py_lint,
            build: py_build,
            evidence: ev,
        });
    }

    tools
}

fn detect_go(all_files: &[String]) -> Option<BuildTool> {
    let gomod = find_root_or_any(all_files, "go.mod")?;
    let ev = vec![gomod];
    Some(BuildTool {
        name: "go".to_string(),
        test: Some(cmd("go test ./...", Certainty::Usual, ev.clone())),
        lint: Some(cmd("go vet ./...", Certainty::Usual, ev.clone())),
        build: Some(cmd("go build ./...", Certainty::Usual, ev.clone())),
        evidence: ev,
    })
}

fn detect_dotnet(all_files: &[String]) -> Option<BuildTool> {
    let mut ev: Vec<String> = all_files
        .iter()
        .filter(|p| {
            let l = p.to_ascii_lowercase();
            l.ends_with(".sln")
                || l.ends_with(".slnx")
                || l.ends_with(".csproj")
                || l.ends_with(".fsproj")
                || l.ends_with(".vbproj")
        })
        .take(3)
        .cloned()
        .collect();
    if ev.is_empty() {
        return None;
    }
    ev.sort();
    Some(BuildTool {
        name: "dotnet".to_string(),
        test: Some(cmd("dotnet test", Certainty::Usual, ev.clone())),
        lint: Some(cmd(
            "dotnet format --verify-no-changes",
            Certainty::Usual,
            ev.clone(),
        )),
        build: Some(cmd("dotnet build", Certainty::Usual, ev.clone())),
        evidence: ev,
    })
}

fn detect_gradle(all_files: &[String]) -> Option<BuildTool> {
    let build_file = find_root_or_any(all_files, "build.gradle.kts")
        .or_else(|| find_root_or_any(all_files, "build.gradle"))
        .or_else(|| find_root_or_any(all_files, "settings.gradle.kts"))
        .or_else(|| find_root_or_any(all_files, "settings.gradle"))?;
    let mut ev = vec![build_file];
    let wrapper = find_root_or_any(all_files, "gradlew");
    let bin = if let Some(w) = wrapper {
        ev.push(w);
        "./gradlew"
    } else {
        "gradle"
    };
    Some(BuildTool {
        name: "gradle".to_string(),
        test: Some(cmd(format!("{bin} test"), Certainty::Usual, ev.clone())),
        lint: Some(cmd(format!("{bin} check"), Certainty::Usual, ev.clone())),
        build: Some(cmd(format!("{bin} build"), Certainty::Usual, ev.clone())),
        evidence: ev,
    })
}

fn detect_maven(all_files: &[String]) -> Option<BuildTool> {
    let pom = find_root_or_any(all_files, "pom.xml")?;
    let mut ev = vec![pom];
    let wrapper = find_root_or_any(all_files, "mvnw");
    let bin = if let Some(w) = wrapper {
        ev.push(w);
        "./mvnw"
    } else {
        "mvn"
    };
    Some(BuildTool {
        name: "maven".to_string(),
        test: Some(cmd(format!("{bin} test"), Certainty::Usual, ev.clone())),
        lint: Some(cmd(format!("{bin} verify"), Certainty::Usual, ev.clone())),
        build: Some(cmd(
            format!("{bin} package -DskipTests"),
            Certainty::Usual,
            ev.clone(),
        )),
        evidence: ev,
    })
}

fn detect_swift(all_files: &[String], special_dirs: &[String]) -> Option<BuildTool> {
    if let Some(pkg) = find_root_or_any(all_files, "package.swift") {
        let ev = vec![pkg];
        return Some(BuildTool {
            name: "swift".to_string(),
            test: Some(cmd("swift test", Certainty::Usual, ev.clone())),
            lint: None,
            build: Some(cmd("swift build", Certainty::Usual, ev.clone())),
            evidence: ev,
        });
    }
    let xcode = special_dirs
        .iter()
        .find(|d| d.ends_with(".xcworkspace") || d.ends_with(".xcodeproj"))?;
    let ev = vec![xcode.clone()];
    Some(BuildTool {
        name: "xcode".to_string(),
        test: Some(cmd("xcodebuild test", Certainty::Usual, ev.clone())),
        lint: None,
        build: Some(cmd("xcodebuild build", Certainty::Usual, ev.clone())),
        evidence: ev,
    })
}

fn detect_make(
    all_files: &[String],
    file_heads: &BTreeMap<String, String>,
) -> Option<BuildTool> {
    let mf = find_root_or_any(all_files, "makefile")
        .or_else(|| find_root_or_any(all_files, "gnumakefile"))?;
    let ev = vec![mf.clone()];
    let targets = file_heads
        .get(&mf)
        .map(|s| parse_make_targets(s))
        .unwrap_or_default();

    let test = if targets.contains("test") {
        Some(cmd("make test", Certainty::Stated, ev.clone()))
    } else {
        None
    };
    let lint = if targets.contains("lint") {
        Some(cmd("make lint", Certainty::Stated, ev.clone()))
    } else if targets.contains("check") {
        Some(cmd("make check", Certainty::Stated, ev.clone()))
    } else {
        None
    };
    let build = if targets.contains("build") {
        Some(cmd("make build", Certainty::Stated, ev.clone()))
    } else if targets.contains("all") {
        Some(cmd("make all", Certainty::Stated, ev.clone()))
    } else {
        Some(cmd("make", Certainty::Usual, ev.clone()))
    };

    Some(BuildTool {
        name: "make".to_string(),
        test,
        lint,
        build,
        evidence: ev,
    })
}

fn parse_make_targets(text: &str) -> BTreeSet<String> {
    let mut targets = BTreeSet::new();
    for line in text.lines() {
        if line.starts_with('\t') || line.starts_with(' ') || line.starts_with('#') {
            continue;
        }
        let Some((lhs, rhs)) = line.split_once(':') else {
            continue;
        };
        if rhs.starts_with('=') {
            continue;
        }
        for tok in lhs.split_whitespace() {
            if tok.starts_with('.') || tok.contains('$') || tok.contains('%') {
                continue;
            }
            if tok
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                targets.insert(tok.to_string());
            }
        }
    }
    targets
}

fn detect_just(
    all_files: &[String],
    file_heads: &BTreeMap<String, String>,
) -> Option<BuildTool> {
    let jf = find_root_or_any(all_files, "justfile")
        .or_else(|| find_root_or_any(all_files, ".justfile"))?;
    let ev = vec![jf.clone()];
    let recipes = file_heads
        .get(&jf)
        .map(|s| parse_just_recipes(s))
        .unwrap_or_default();

    let test = if recipes.contains("test") {
        Some(cmd("just test", Certainty::Stated, ev.clone()))
    } else {
        None
    };
    let lint = if recipes.contains("lint") {
        Some(cmd("just lint", Certainty::Stated, ev.clone()))
    } else if recipes.contains("check") {
        Some(cmd("just check", Certainty::Stated, ev.clone()))
    } else {
        None
    };
    let build = if recipes.contains("build") {
        Some(cmd("just build", Certainty::Stated, ev.clone()))
    } else {
        None
    };

    Some(BuildTool {
        name: "just".to_string(),
        test,
        lint,
        build,
        evidence: ev,
    })
}

fn parse_just_recipes(text: &str) -> BTreeSet<String> {
    let mut recipes = BTreeSet::new();
    for line in text.lines() {
        if line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') {
            continue;
        }
        let trimmed = line.trim_start_matches('@');
        if trimmed.starts_with("set ")
            || trimmed.starts_with("export ")
            || trimmed.starts_with("alias ")
        {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            continue;
        };
        if rhs.starts_with('=') {
            continue;
        }
        if let Some(name) = lhs.split_whitespace().next() {
            if name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                recipes.insert(name.to_string());
            }
        }
    }
    recipes
}

/// Extract CI workflow files and their literal `run` lines without interpreting them.
pub fn extract_ci_files(
    all_files: &[String],
    file_heads: &BTreeMap<String, String>,
) -> Vec<CiFile> {
    let mut ci_files = Vec::new();
    for path in all_files {
        if !is_ci_file(path) {
            continue;
        }
        let commands = file_heads
            .get(path)
            .map(|text| extract_run_lines(text))
            .unwrap_or_default();
        ci_files.push(CiFile {
            path: path.clone(),
            commands,
            evidence: vec![path.clone()],
        });
    }
    ci_files.sort_by(|a, b| a.path.cmp(&b.path));
    ci_files
}

fn is_ci_file(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    if (lower.starts_with(".github/workflows/")
        || lower.starts_with(".forgejo/workflows/")
        || lower.starts_with(".gitea/workflows/")
        || lower.starts_with(".woodpecker/"))
        && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
    {
        return true;
    }
    matches!(
        lower.as_str(),
        ".gitlab-ci.yml"
            | ".circleci/config.yml"
            | "azure-pipelines.yml"
            | "jenkinsfile"
            | ".buildkite/pipeline.yml"
            | ".woodpecker.yml"
    )
}

/// Extract literal `run:` command lines from YAML workflow files.
pub fn extract_run_lines(yaml_text: &str) -> Vec<String> {
    let mut commands = Vec::new();
    let lines: Vec<&str> = yaml_text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let raw = lines[i].trim_end_matches('\r');
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let trimmed = raw.trim_start_matches(' ');

        // Handle both `run: ...` and `- run: ...`
        let after_run = if let Some(rest) = trimmed.strip_prefix("run:") {
            Some((indent, rest))
        } else if let Some(rest) = trimmed.strip_prefix("- run:") {
            Some((indent + 2, rest))
        } else {
            None
        };

        if let Some((key_indent, rest)) = after_run {
            let val = rest.trim();
            if val == "|" || val == "|-" || val == "|+" || val == ">" || val == ">-" || val == ">+"
            {
                i += 1;
                while i < lines.len() {
                    let sub_raw = lines[i].trim_end_matches('\r');
                    let sub_trimmed = sub_raw.trim();
                    if sub_trimmed.is_empty() {
                        i += 1;
                        continue;
                    }
                    let sub_indent = sub_raw.len() - sub_raw.trim_start_matches(' ').len();
                    if sub_indent <= key_indent {
                        break;
                    }
                    if !sub_trimmed.starts_with('#') {
                        commands.push(sub_trimmed.to_string());
                    }
                    i += 1;
                }
                continue;
            } else if !val.is_empty() && !val.starts_with('#') {
                let unquoted = strip_matching_quotes(val);
                if !unquoted.is_empty() {
                    commands.push(unquoted.to_string());
                }
            }
        }
        i += 1;
    }

    commands
}

fn strip_matching_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

/// Propose the smallest ordered list of commands that proves a change, with a one-sentence reason.
pub fn propose_check(
    all_files: &[String],
    ci_files: &[CiFile],
    build_tools: &[BuildTool],
) -> ProposedCheck {
    // 1. Prefer a repository-local gate script if present.
    for candidate in GATE_SCRIPT_CANDIDATES {
        if let Some(found) = all_files.iter().find(|p| p.as_str() == *candidate) {
            return ProposedCheck {
                commands: vec![found.clone()],
                reason: format!("The folder provides its own gate script at {found}."),
                evidence: vec![found.clone()],
            };
        }
    }

    // 2. Prefer a CI workflow file that declares `run` commands.
    let preferred_ci = ci_files
        .iter()
        .filter(|c| !c.commands.is_empty())
        .min_by_key(|c| {
            let lower = c.path.to_ascii_lowercase();
            let priority = if lower.contains("ci.")
                || lower.contains("check.")
                || lower.contains("test.")
                || lower.contains("verify.")
            {
                0
            } else {
                1
            };
            (priority, c.path.clone())
        });

    if let Some(ci) = preferred_ci {
        let mut unique = Vec::new();
        for c in &ci.commands {
            if !unique.contains(c) {
                unique.push(c.clone());
            }
            if unique.len() >= 6 {
                break;
            }
        }
        return ProposedCheck {
            commands: unique,
            reason: format!("The CI workflow at {} already names the check commands.", ci.path),
            evidence: vec![ci.path.clone()],
        };
    }

    // 3. Fall back to detected build tools, preferring stated commands over usual defaults.
    if !build_tools.is_empty() {
        let mut commands = Vec::new();
        let mut evidence = BTreeSet::new();
        let mut tool_names = Vec::new();

        // Order tools so ones with stated commands come first.
        let mut ordered: Vec<&BuildTool> = build_tools.iter().collect();
        ordered.sort_by_key(|t| {
            let has_stated = [t.test.as_ref(), t.lint.as_ref(), t.build.as_ref()]
                .into_iter()
                .flatten()
                .any(|c| c.certainty == Certainty::Stated);
            if has_stated {
                0
            } else {
                1
            }
        });

        for tool in ordered {
            let mut added_for_tool = false;
            if let Some(lint) = &tool.lint {
                if lint.certainty == Certainty::Stated && !commands.contains(&lint.command) {
                    commands.push(lint.command.clone());
                    for e in &lint.evidence {
                        evidence.insert(e.clone());
                    }
                    added_for_tool = true;
                }
            }
            if let Some(test) = &tool.test {
                if !commands.contains(&test.command) {
                    commands.push(test.command.clone());
                    for e in &test.evidence {
                        evidence.insert(e.clone());
                    }
                    added_for_tool = true;
                }
            } else if let Some(build) = &tool.build {
                if !commands.contains(&build.command) {
                    commands.push(build.command.clone());
                    for e in &build.evidence {
                        evidence.insert(e.clone());
                    }
                    added_for_tool = true;
                }
            }
            if added_for_tool {
                tool_names.push(tool.name.as_str());
            }
        }

        if !commands.is_empty() {
            let names = tool_names.join(", ");
            return ProposedCheck {
                commands,
                reason: format!("Runs the standard verification commands for {names}."),
                evidence: evidence.into_iter().collect(),
            };
        }
    }

    ProposedCheck {
        commands: Vec::new(),
        reason: "No gate script, CI workflow, or build tool was detected to propose a check."
            .to_string(),
        evidence: Vec::new(),
    }
}

//! The tools take an absolute path that lands inside the folder. What is judged must not depend on
//! how the model spelled the path: the same file is the same step.
use eva_approvals::{decide, judge_call, keeps_data_in, Boxes, Mode, Verdict};
use serde_json::json;

const MODES: [Mode; 6] = [Mode::Strict, Mode::Changes, Mode::Edits, Mode::Smart, Mode::Everything(Boxes { in_my_name: false, deletes: false }), Mode::Full];

#[test]
fn a_file_is_judged_the_same_written_relative_or_absolute() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let (own, project) = (root.join("eva-data"), root.join("demo-repo"));
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("api.token"), "x").unwrap();
    std::fs::write(project.join(".env"), "KEY=x\n").unwrap();
    std::fs::write(project.join("src/a.rs"), "fn main() {}\n").unwrap();
    keeps_data_in(&own);

    for tool in ["write_file", "edit_file"] {
        for file in ["src/a.rs", ".env", "../eva-data/api.token", "src/../.env", ".git/hooks/pre-commit"] {
            let here = json!({ "path": file, "content": "x" });
            let there = json!({ "path": project.join(file).display().to_string(), "content": "x" });
            let (here, there) = (judge_call(tool, &here, &project), judge_call(tool, &there, &project));
            for mode in MODES {
                assert_eq!(decide(mode, &here), decide(mode, &there), "{tool} {file} {mode:?}");
            }
            assert_eq!(here.findings, there.findings, "{tool} {file}");
        }
        // A folder that holds Eva's own data: a short name hides neither her files nor a hook.
        for (at, file) in [(&root, "eva-data/api.token"), (&project, ".git/hooks/pre-commit"), (&project, ".env")] {
            for path in [file.to_string(), at.join(file).display().to_string()] {
                let step = judge_call(tool, &json!({ "path": path, "content": "x" }), at);
                for mode in [Mode::Strict, Mode::Changes, Mode::Edits, Mode::Smart] {
                    assert_ne!(decide(mode, &step), Verdict::Run, "{tool} {path} {mode:?}");
                }
            }
        }
    }
}

/// Another agent edits a file over a link: what counts is the file it leads to.
#[cfg(unix)]
#[test]
fn a_change_over_a_link_is_judged_by_the_file_it_leads_to() {
    use eva_approvals::{assess, reason, ApprovalSubject};
    use std::os::unix::fs::symlink;
    let folder = tempfile::tempdir().unwrap();
    // Where the project itself lies says nothing about its files.
    let project = folder.path().canonicalize().unwrap().join(".aws/demo-repo");
    std::fs::create_dir_all(project.join(".git/hooks")).unwrap();
    for file in [".env", "notes.txt", ".git/hooks/pre-commit"] {
        std::fs::write(project.join(file), "x\n").unwrap();
    }
    for (link, to) in [("to-env", ".env"), ("to-hook", ".git/hooks/pre-commit"), ("to-notes", "notes.txt")] {
        symlink(to, project.join(link)).unwrap();
    }
    let why = |path: &str| -> Vec<&str> {
        let subject = ApprovalSubject { paths: vec![path.into()], ..Default::default() };
        assess("edit", &subject, &project).findings.iter().map(|finding| finding.reason).collect()
    };
    assert_eq!(why("to-env"), [reason::SECRETS_CHANGE]);
    assert_eq!(why("to-hook"), [reason::RUNS_LATER]);
    assert_eq!(why("to-notes"), Vec::<&str>::new());
    assert_eq!(why("new.txt"), Vec::<&str>::new());

    let outside = folder.path().join(".env");
    std::fs::write(&outside, "KEY=x\n").unwrap();
    symlink(outside, project.join("outside")).unwrap();
    std::fs::create_dir(project.join(".codex")).unwrap();
    symlink(".codex", project.join("settings")).unwrap();
    let command = |name| eva_approvals::analyze_command(&format!("echo x > {name}"), &project);
    for name in ["to-env", "outside", "settings/auth.json"] {
        assert!(why(name).contains(&reason::SECRETS_CHANGE), "{name}");
        assert!(command(name).findings.iter().any(|f| f.reason == reason::SECRETS_CHANGE), "{name}");
    }
    assert!(command("to-hook").findings.iter().any(|f| f.reason == reason::RUNS_LATER));
    for name in ["to-hook", "to-notes", "new.txt"] {
        assert!(!command(name).findings.iter().any(|f| f.reason == reason::SECRETS_CHANGE), "{name}");
    }
}

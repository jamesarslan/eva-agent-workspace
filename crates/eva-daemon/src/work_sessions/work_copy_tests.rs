use super::cleanup::{Cleanup, Mode};
use super::machine::Machine;
use super::*;
use crate::config::EvaConfig;
use crate::projects;
use crate::work_sessions::{db_list_events, CreateWorkSessionRequest, WorkSession};
use std::fs;
use std::sync::Arc;

pub(super) struct Home {
    pub(super) dir: tempfile::TempDir,
    pub(super) manager: Arc<WorkSessionManager>,
    pub(super) db: EvaDb,
    pub(super) project: String,
}

pub(super) fn run(folder: &Path, args: &[&str]) -> String {
    let who = ["-c", "user.name=Demo", "-c", "user.email=demo@example.com"];
    git(folder, &[&who[..], args].concat()).unwrap_or_else(|e| panic!("git {args:?}: {e}"))
}

/// A project with one commit, and an Eva that removes a finished copy when its session ends.
pub(super) fn home() -> Home {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    let repo = projects::canonicalize_clean(repo).unwrap();
    run(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join(".gitignore"), "target/\nnode_modules/\nout/\nbuild/\n*.log\n.env\n").unwrap();
    fs::write(repo.join("app.txt"), "one\n").unwrap();
    run(&repo, &["add", "."]);
    run(&repo, &["commit", "-q", "-m", "Start"]);
    let db = EvaDb::open(dir.path().join("data").join("eva.db")).unwrap();
    let manager = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    let projects::AddOutcome::Added(added) =
        projects::add_project_with_sandbox(&db, &repo, Some("demo-repo"), false).unwrap()
    else {
        panic!("project not added");
    };
    manager.copies.set_machine(Machine { programs: |_| Ok(Vec::new()), merged_pull: |_, _, _| Err("no network in tests".into()) });
    manager.copies.set("owner", Cleanup { mode: Mode::Auto, days: 0, remove_branch: false }).unwrap();
    Home { dir, manager, db, project: added.id }
}

impl Home {
    pub(super) fn repo(&self) -> PathBuf {
        projects::canonicalize_clean(self.dir.path().join("demo-repo")).unwrap()
    }

    pub(super) async fn start(&self) -> (WorkSession, PathBuf) {
        let request = CreateWorkSessionRequest {
            project_id: Some(self.project.clone()),
            harness: Some("eva".into()),
            trust_mode: Some("strict".into()),
            worktree: Some(true),
            session_only: true,
            ..Default::default()
        };
        let session = self.manager.create_session("owner", request).await.unwrap();
        let folder = PathBuf::from(&session.cwd);
        assert!(folder.join("app.txt").is_file());
        (session, folder)
    }

    pub(super) async fn end(&self, id: &str) -> String {
        assert_eq!(self.manager.end_session("owner", id).await.unwrap().status, "ended");
        let events = db_list_events(&self.db, id, 0, 500).unwrap();
        let last = events.iter().rev().find(|e| e.payload["state"] == "work_copy").expect("a recorded result");
        last.payload["text"].as_str().unwrap().to_string()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_clean_work_copy_is_removed_with_its_build_output() {
    let home = home();
    let (session, folder) = home.start().await;
    // A commit that main holds, and ignored build output, are both safe to let go.
    run(&folder, &["switch", "-q", "-c", "agent/fix"]);
    fs::write(folder.join("app.txt"), "two\n").unwrap();
    run(&folder, &["commit", "-q", "-am", "Fix"]);
    run(&home.repo(), &["merge", "-q", "--ff-only", "agent/fix"]);
    fs::create_dir_all(folder.join("target/debug")).unwrap();
    fs::write(folder.join("target/debug/app"), vec![0u8; 2_000_000]).unwrap();
    fs::write(folder.join("target/CACHEDIR.TAG"), [CACHE_TAG, b"\n"].concat()).unwrap();
    let text = home.end(&session.id).await;
    assert_eq!(text, "Work copy removed (2 MB). Everything in it is in main. Git holds everything else that was in it. Tools can make these again: target/.");
    assert!(!folder.exists());
    assert_eq!(run(&home.repo(), &["log", "-1", "--format=%s", "agent/fix"]).trim(), "Fix");
    assert!(!run(&home.repo(), &["worktree", "list"]).contains(&session.id));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsaved_changes_keep_a_work_copy() {
    let home = home();
    // A person's own Git setting must not hide new files from the check.
    run(&home.repo(), &["config", "status.showUntrackedFiles", "no"]);
    type Change = fn(&Path);
    let cases: [(&str, Change, &str); 5] = [
        ("edited", |f| fs::write(f.join("app.txt"), "changed\n").unwrap(), "1 unsaved change."),
        ("new file", |f| fs::write(f.join("notes.md"), "new\n").unwrap(), "1 unsaved change."),
        ("hidden edit", |f| {
            run(f, &["update-index", "--assume-unchanged", "app.txt"]);
            fs::write(f.join("app.txt"), "changed\n").unwrap();
        }, "1 unsaved change."),
        ("ignored settings", |f| fs::write(f.join(".env"), "MODE=demo\n").unwrap(), "1 file that Git ignores."),
        ("merge", |f| fs::write(f.join(run(f, &["rev-parse", "--git-dir"]).trim()).join("MERGE_HEAD"), "x").unwrap(), "a merge that is not finished"),
    ];
    for (name, change, reason) in cases {
        let (session, folder) = home.start().await;
        change(&folder);
        let text = home.end(&session.id).await;
        assert!(text.starts_with("Work copy kept") && text.contains(reason), "{name}: {text}");
        assert!(folder.join("app.txt").is_file(), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ignored_results_keep_a_work_copy_and_are_named() {
    let home = home();
    // Each of these can be the only copy of what the agent made. `target` has no cache tag here.
    for path in ["out/report.md", "build/local-settings.json", "target/notes.md", "results.log"] {
        let (session, folder) = home.start().await;
        fs::create_dir_all(folder.join(path).parent().unwrap()).unwrap();
        fs::write(folder.join(path), "result\n").unwrap();
        fs::create_dir_all(folder.join("node_modules/demo")).unwrap();
        fs::write(folder.join("node_modules/demo/index.js"), "").unwrap();
        let text = home.end(&session.id).await;
        assert!(text.starts_with("Work copy kept") && text.contains("1 file that Git ignores"), "{path}: {text}");
        assert!(folder.join(path).is_file(), "{path}");
        let copy = home.manager.work_copy(&session.id).unwrap();
        let shown = copy["ignored"][0].as_str().unwrap();
        assert!(path.starts_with(shown), "{path}: {shown}");
        assert_eq!(copy["rebuilt"], json!(["node_modules/"]));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_submodule_keeps_a_work_copy_and_is_named_before_removal() {
    let home = home();
    let lib = home.dir.path().join("demo-lib");
    fs::create_dir_all(&lib).unwrap();
    run(&lib, &["init", "-q", "-b", "main"]);
    fs::write(lib.join("lib.txt"), "one\n").unwrap();
    run(&lib, &["add", "."]);
    run(&lib, &["commit", "-q", "-m", "Library"]);
    let local = ["-c", "protocol.file.allow=always"];
    run(&home.repo(), &[&local[..], &["submodule", "add", "-q", &lib.to_string_lossy(), "lib"]].concat());
    run(&home.repo(), &["commit", "-q", "-m", "Use the library"]);

    // A submodule that was never filled holds nothing.
    let (empty, folder) = home.start().await;
    assert!(home.end(&empty.id).await.starts_with("Work copy removed"));
    assert!(!folder.exists());

    // The branch holds only the number of the new commit. The commit itself is in the copy.
    let (session, folder) = home.start().await;
    run(&folder, &[&local[..], &["submodule", "update", "-q", "--init"]].concat());
    fs::write(folder.join("lib/lib.txt"), "two\n").unwrap();
    run(&folder.join("lib"), &["commit", "-q", "-am", "Only here"]);
    run(&folder, &["switch", "-q", "-c", "agent/lib"]);
    run(&folder, &["commit", "-q", "-am", "Move the library"]);
    let text = home.end(&session.id).await;
    assert!(text.contains("another repository that Eva cannot check: lib."), "{text}");
    fs::write(folder.join("notes.md"), "new\n").unwrap();
    let copy = home.manager.work_copy(&session.id).unwrap();
    assert_eq!(copy["changed"], json!(["notes.md"]), "the rest is still named");
    let reason = copy["reason"].as_str().unwrap();
    assert!(reason.contains("lib.") && reason.contains("1 unsaved change."), "{reason}");

    // Emptying the folder leaves its commits with the copy.
    run(&folder, &["submodule", "deinit", "-q", "-f", "lib"]);
    fs::remove_file(folder.join("notes.md")).unwrap();
    assert!(look(&folder).keeps().unwrap().contains("history of another repository"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn commits_that_no_branch_holds_keep_a_work_copy() {
    let home = home();
    let commit = |folder: &Path| {
        fs::write(folder.join("app.txt"), "two\n").unwrap();
        run(folder, &["commit", "-q", "-am", "Loose work"]);
    };
    let (here, folder) = home.start().await;
    commit(&folder);
    assert!(home.end(&here.id).await.contains("1 commit on no branch"));
    assert_eq!(look(&folder).commits.len(), 1);

    // The agent committed and then went back to main. HEAD alone would look safe.
    let (moved, folder) = home.start().await;
    commit(&folder);
    run(&folder, &["checkout", "-q", "--detach", "main"]);
    assert!(home.end(&moved.id).await.contains("1 commit on no branch"));
    assert!(folder.exists());

    // A branch in the project makes the same commit safe.
    let loose = look(&folder).commits[0].split(' ').next().unwrap().to_string();
    run(&home.repo(), &["branch", "keep", &loose]);
    assert_eq!(look(&folder).keeps(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_eva_did_not_make_is_never_removed() {
    let home = home();
    let request = CreateWorkSessionRequest {
        project_id: Some(home.project.clone()),
        harness: Some("eva".into()),
        trust_mode: Some("strict".into()),
        session_only: true,
        ..Default::default()
    };
    let session = home.manager.create_session("owner", request).await.unwrap();
    home.manager.end_session("owner", &session.id).await.unwrap();
    assert!(home.repo().join("app.txt").is_file());
    let events = db_list_events(&home.db, &session.id, 0, 500).unwrap();
    assert!(events.iter().all(|e| e.payload["state"] != "work_copy"));

    let mut other = session.clone();
    other.worktree = true;
    assert_eq!(own_folder(&home.db.data_dir(), &other), None);

    // Without its link the copy is just a folder inside another folder.
    let (broken, folder) = home.start().await;
    fs::remove_file(folder.join(".git")).unwrap();
    assert!(home.end(&broken.id).await.contains("no longer connected"));
    assert!(folder.join("app.txt").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_kept_copy_needs_an_ended_session_and_what_was_shown() {
    let home = home();
    let (session, folder) = home.start().await;
    fs::write(folder.join("notes.md"), "new\n").unwrap();
    let open = home.manager.work_copy(&session.id).unwrap();
    assert_eq!(open["in_use"], true);
    let stamp = open["stamp"].as_str().unwrap().to_string();
    assert!(home.manager.remove_work_copy("owner", &session.id, &stamp).is_err());

    home.end(&session.id).await;
    let list = home.manager.work_copies(false);
    assert_eq!(list["copies"].as_array().unwrap().len(), 1);
    assert_eq!(list["copies"][0]["changed"], json!(["notes.md"]));
    assert!(list["total_bytes"].as_u64().unwrap() > 0);

    // Each change makes what the person saw out of date, also one that keeps the size.
    let stamp = || home.manager.work_copy(&session.id).unwrap()["stamp"].as_str().unwrap().to_string();
    let changes: [fn(&Path); 3] = [
        |f| fs::write(f.join("more.md"), "newer\n").unwrap(),
        |f| fs::write(f.join("notes.md"), "old\n").unwrap(),
        |f| drop(run(f, &["switch", "-q", "-c", "agent/later"])),
    ];
    for change in changes {
        let seen = stamp();
        assert_eq!(seen, stamp(), "looking changes nothing");
        change(&folder);
        let refused = home.manager.remove_work_copy("owner", &session.id, &seen).unwrap_err();
        assert!(matches!(refused, WorkSessionError::Conflict { code: "work_copy_changed", .. }));
        assert!(folder.exists());
    }

    let stamp = stamp();
    home.manager.remove_work_copy("owner", &session.id, &stamp).unwrap();
    assert!(!folder.exists());
    for bad in ["../demo-repo", "", "missing", ".."] {
        assert!(home.manager.work_copy(bad).is_err(), "{bad}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_states_the_facts_and_hides_secrets() {
    use crate::work_sessions::handover::Notes;
    let home = home();
    let (session, folder) = home.start().await;
    fs::write(folder.join("notes.md"), "new\n").unwrap();
    let live = home.manager.get_live(&session.id).unwrap();
    live.append_event("user_message", json!({ "message": "Fix the total on the report" }));
    live.append_event("todo_update", json!({ "items": [
        { "title": "Find the cause", "status": "completed" },
        { "title": "Fix the total", "status": "in_progress" },
    ] }));
    let draft = home.manager.handover(&session.id, None).unwrap();
    assert_eq!((draft.notes.goal.as_str(), draft.notes_from), ("Fix the total on the report", "first_message"));
    assert_eq!(draft.notes.next, "Continue with: Fix the total");
    let head = run(&folder, &["rev-parse", "HEAD"]);
    for fact in [head.trim(), "`?? notes.md`", "- Fix the total\n", "- Find the cause\n", &session.id, "only in this folder", "Branch: none"] {
        assert!(draft.text.contains(fact), "{fact}: {}", draft.text);
    }
    assert!(!draft.hidden);

    let key = ["sk", "proj", &"sample".repeat(4)].join("-");
    let edited = Notes { goal: format!("Use {key} to sign in"), decisions: "Wait for the owner".into(), next: String::new() };
    let safe = home.manager.handover(&session.id, Some(edited)).unwrap();
    assert!(safe.hidden && !safe.text.contains(&key) && !safe.notes.goal.contains(&key));
    assert!(safe.text.contains("Wait for the owner") && safe.text.contains("## Next safe step\n\nNot written."));

    // The agent's own answer is used once it follows the three headings.
    live.append_event("assistant_text", json!({ "text": "Goal: Correct totals\nDecisions: none\nNext safe step: Run the tests" }));
    let draft = home.manager.handover(&session.id, None).unwrap();
    assert_eq!((draft.notes.goal.as_str(), draft.notes_from), ("Correct totals", "agent"));

    // A correction invalidates both the old notes and their suggested next step. The earlier
    // list is still useful as a record, but is no longer an instruction for the next agent.
    live.append_event("user_message", json!({"message": "Only describe the cause. No changes."}));
    let corrected = home.manager.handover(&session.id, None).unwrap();
    assert!(corrected.text.contains("Only describe the cause.") && !corrected.text.contains("Run the tests"));
    assert!(corrected.text.contains("predates the latest request") && !corrected.notes.next.starts_with("Continue with:"));
    live.append_event("user_message", json!({"message": crate::work_sessions::handover::ASK_FOR_NOTES}));
    live.append_event("assistant_text", json!({"text": "Goal: Explain totals\nDecisions: No changes\nNext safe step: Trace the sum"}));
    let revised = home.manager.handover(&session.id, None).unwrap();
    assert_eq!(revised.notes.goal, "Explain totals");
    assert!(revised.text.contains("Only describe the cause.") && !revised.text.contains("Write a short handover"));
    let edited = home.manager.handover(&session.id, Some(Notes { next: "Read the report".into(), ..revised.notes })).unwrap();
    assert!(edited.text.contains("Read the report") && !edited.text.contains("Trace the sum"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_names_only_changes_in_the_project_even_before_the_first_commit() {
    let home = home();
    let outer = home.dir.path().join("another-repo");
    let inner = outer.join("part");
    fs::create_dir_all(&inner).unwrap();
    let inner = projects::canonicalize_clean(inner).unwrap();
    run(&outer, &["init", "-q", "-b", "main"]);
    fs::write(outer.join("sibling.txt"), "not this project").unwrap();
    fs::write(inner.join("report.txt"), "this project").unwrap();
    fs::write(inner.join("credentials.txt"), "private name").unwrap();
    run(&outer, &["add", "."]);
    let projects::AddOutcome::Added(project) =
        projects::add_project_with_sandbox(&home.db, &inner, Some("part"), false).unwrap()
    else { panic!("project not added") };
    let session = home.manager.create_session("owner", CreateWorkSessionRequest {
        project_id: Some(project.id), harness: Some("eva".into()), trust_mode: Some("strict".into()),
        session_only: true, ..Default::default()
    }).await.unwrap();
    let draft = home.manager.handover(&session.id, None).unwrap();
    assert!(draft.text.contains("no commit") && draft.text.contains("report.txt"), "{}", draft.text);
    assert!(!draft.text.contains("sibling.txt") && !draft.text.contains("credentials.txt"));
    run(&outer, &["commit", "-qm", "Notes about sibling.txt"]);
    fs::write(outer.join("sibling.txt"), "other change").unwrap();
    fs::write(inner.join("report.txt"), "updated").unwrap();
    let draft = home.manager.handover(&session.id, None).unwrap();
    assert!(draft.text.contains("` M report.txt`"), "{}", draft.text);
    assert!(!draft.text.contains("sibling.txt") && !draft.text.contains("part/report.txt"));
    home.manager.end_session("owner", &session.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_task_list_stays_readable_after_the_session_stops() {
    let home = home();
    let (session, _) = home.start().await;
    let list = |m: &WorkSessionManager| m.open_work(&m.list_sessions(50).unwrap(), &m.list_needs_you());
    assert!(list(&home.manager).is_empty(), "nothing is known yet");
    let live = home.manager.get_live(&session.id).unwrap();
    live.append_event("todo_update", json!({ "items": [{ "title": "First", "status": "pending" }] }));
    live.append_event("todo_update", json!({ "items": [
        { "title": "First", "status": "completed" }, { "title": "Second", "status": "pending" },
    ] }));
    let open = list(&home.manager);
    assert_eq!(open[0]["session_id"], json!(session.id));
    assert_eq!(open[0]["left"]["left"], json!(["Second"]));
    home.end(&session.id).await;
    assert!(list(&home.manager).is_empty(), "an ended session is not open work");
    let left = home.manager.left(&session.id).unwrap();
    assert_eq!((left.done_count, left.left_count), (1, 1));
    assert!(left.reported_at.is_some());
    assert!(left.next.starts_with("1 task was not finished."), "{}", left.next);
}

#[test]
fn status_lines_become_changes_and_ignored_files() {
    let raw = " M app.txt\0R  new.txt\0a.c\0?? notes.txt\0 R moved.txt\0b\0?? notes/\0!! target/\0!! .env\0x\0";
    let (changed, ignored) = read_status(raw);
    assert_eq!(changed, ["app.txt", "new.txt", "notes.txt", "moved.txt", "notes/"]);
    assert_eq!(ignored, ["target/", ".env"]);
}

#[test]
fn only_folders_that_a_tool_fills_count_as_rebuilt() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("env")).unwrap();
    fs::write(dir.path().join("env/pyvenv.cfg"), "home = /usr\n").unwrap();
    for path in ["web/node_modules/", "app/__pycache__/", "env/", "app/main.pyc", ".DS_Store"] {
        assert!(is_rebuilt(dir.path(), path), "{path}");
    }
    for path in ["target/", "dist/", "build/", "out/", "coverage/", ".cache/", "run.log", "note.tmp", ".env"] {
        assert!(!is_rebuilt(dir.path(), path), "{path}");
    }
}

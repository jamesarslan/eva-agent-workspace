use super::*;
use crate::config::EvaConfig;
use crate::git_read::git;
use crate::projects::{add_project, add_project_with_sandbox, canonicalize_clean, projects_around, AddOutcome, Project};
use crate::work_sessions::{db_save_profile, CreateWorkSessionRequest, WorkSessionError, WorkSessionManager, WorkSessionProfile};
use eva_worklevel::{SetFrom, WorkLevel};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    db: EvaDb,
    manager: Arc<WorkSessionManager>,
}

/// A home folder with the folders of three projects, and none of them added yet.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = canonicalize_clean(dir.path()).unwrap();
    for folder in ["demo-coast/src/deep", "demo-coast/open", "demo-coast-2", "elsewhere"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    let db = EvaDb::open(dir.path().join("data/eva.db")).unwrap();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, SetFrom::Computer).unwrap();
    let manager = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db.clone()));
    Fixture { _dir: dir, root, db, manager }
}

fn run(folder: &Path, args: &[&str]) {
    let who = ["-c", "user.name=Demo", "-c", "user.email=demo@example.com"];
    git(folder, &[&who[..], args].concat()).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
}

impl Fixture {
    fn project(&self, folder: &str, sandbox: bool) -> Project {
        match add_project_with_sandbox(&self.db, &self.root.join(folder), None, sandbox).unwrap() {
            AddOutcome::Added(project) | AddOutcome::AlreadyAdded(project) => project,
        }
    }

    fn around(&self, folder: impl AsRef<Path>) -> Vec<String> {
        projects_around(&self.db, folder.as_ref()).unwrap().into_iter().map(|p| p.name).collect()
    }

    /// Make a repository of this folder, and a work copy of it.
    fn copy(&self, folder: &str, copy: &str) -> PathBuf {
        let folder = self.root.join(folder);
        run(&folder, &["init", "-q", "-b", "main"]);
        fs::write(folder.join("src/app.txt"), "one\n").unwrap();
        run(&folder, &["add", "."]);
        run(&folder, &["commit", "-q", "-m", "Start"]);
        let copy = self.root.join(copy);
        run(&folder, &["worktree", "add", "-q", "--detach", copy.to_str().unwrap()]);
        copy
    }

    /// The sandbox and the access that a session gets. Where this computer has no sandbox, a session
    /// that needs one is refused.
    async fn starts(&self, request: serde_json::Value) -> (bool, String) {
        let mut request: CreateWorkSessionRequest = serde_json::from_value(request).unwrap();
        request.harness = Some("eva".into());
        match self.manager.create_session("owner", request).await {
            Ok(session) => {
                self.manager.end_session("owner", &session.id).await.unwrap();
                (session.sandbox_enabled, session.trust_mode)
            }
            Err(WorkSessionError::Conflict { code: "sandbox_unavailable", .. }) => (true, String::new()),
            Err(e) => panic!("{e:?}"),
        }
    }
}

#[test]
fn a_folder_belongs_to_the_nearest_project_around_it() {
    let f = fixture();
    f.project("demo-coast", true);
    f.project("demo-coast/open", false);
    for inside in ["demo-coast", "demo-coast/src/deep", "demo-coast/src/../src", "elsewhere/../demo-coast/src", "demo-coast/not/there/yet"] {
        assert_eq!(f.around(f.root.join(inside)), ["demo-coast"], "{inside}");
    }
    assert_eq!(f.around(f.root.join("demo-coast/open")), ["open"], "somebody added this one");
    for outside in ["", "demo-coast-2", "elsewhere", "demo-coast/../elsewhere"] {
        assert!(f.around(f.root.join(outside)).is_empty(), "{outside}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(f.root.join("demo-coast/src"), f.root.join("elsewhere/link")).unwrap();
        assert_eq!(f.around(f.root.join("elsewhere/link/deep")), ["demo-coast"]);
    }
    // The disk of a Mac or of Windows takes both spellings for one folder.
    if f.root.join("DEMO-COAST").is_dir() {
        assert_eq!(f.around(f.root.join("DEMO-Coast/SRC")), ["demo-coast"]);
    }
}

#[test]
fn a_work_copy_belongs_to_the_project_it_was_made_from() {
    let f = fixture();
    let project = f.project("demo-coast", true);
    let copy = f.copy("demo-coast", "elsewhere/copy");
    for folder in [copy.clone(), copy.join("src"), copy.join("only/here")] {
        assert_eq!(f.around(&folder), ["demo-coast"], "{}", folder.display());
    }
    // Both count when the copy lies in another project.
    f.project("elsewhere", false);
    assert_eq!(f.around(copy.join("src")), ["demo-coast", "elsewhere"]);
    // A copy that is a project itself, and one that Eva made of it.
    f.project("elsewhere/copy", false);
    assert_eq!(f.around(copy.join("src")), ["copy"]);
    crate::projects::remove_project(&f.db, &project.id).unwrap();
    let id = f.project("elsewhere/copy", false).id;
    let own = f.db.data_dir().join("worktrees/ws_1");
    run(&copy, &["worktree", "add", "-q", "--detach", own.to_str().unwrap()]);
    assert!(f.around(own.join("src")).is_empty(), "Git names only the first folder");
    let sql = "INSERT INTO work_sessions(id,project_id,cwd,harness,status,worktree,title,created_at,updated_at) VALUES('ws_1',?1,'','claude','ended',1,'','','')";
    f.db.open_conn().unwrap().execute(sql, [&id]).unwrap();
    assert_eq!(f.around(own.join("src")), ["copy"]);
}

#[test]
fn a_folder_that_nobody_chose_a_sandbox_for_keeps_the_one_around_it() {
    let f = fixture();
    f.project("demo-coast", true);
    let added = |folder: &str| match add_project(&f.db, &f.root.join(folder), None).unwrap() {
        AddOutcome::Added(project) => project.sandbox_enabled,
        AddOutcome::AlreadyAdded(project) => panic!("{project:?}"),
    };
    assert!(added("demo-coast/src"));
    assert!(!added("elsewhere"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_in_a_folder_gets_the_sandbox_and_the_access_of_its_project() {
    let f = fixture();
    let project = f.project("demo-coast", true);
    let copy = f.copy("demo-coast", "elsewhere/copy");
    let profile = WorkSessionProfile {
        project_id: project.id,
        harness: "eva".into(),
        preset: String::new(),
        model_connection: String::new(),
        agent_model: String::new(),
        trust_mode: "strict".into(),
        native_tools: false,
        advisor: false,
        worktree: false,
        updated_at: String::new(),
    };
    db_save_profile(&f.db, &profile).unwrap();
    for folder in [f.root.join("demo-coast/src"), copy.join("src")] {
        let (sandbox, access) = f.starts(serde_json::json!({"cwd": folder})).await;
        assert!(sandbox && matches!(access.as_str(), "strict" | ""), "{}: {sandbox} {access}", folder.display());
    }
    let (sandbox, access) = f.starts(serde_json::json!({"cwd": f.root.join("elsewhere")})).await;
    assert_eq!((sandbox, access.as_str()), (false, "experienced_engineer"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_keeps_the_sandbox_and_the_access_of_its_earlier_session() {
    let f = fixture();
    let folder = f.root.join("elsewhere");
    let had = |id: &str, sandbox: bool, access: &str| {
        let sql = "INSERT INTO work_sessions(id,cwd,harness,status,harness_session_id,sandbox_enabled,trust_mode,title,created_at,updated_at)
                   VALUES('ws_'||?1,'/demo-repo','claude','ended',?1,?2,?3,'','2026-12-04','2026-12-04')";
        f.db.open_conn().unwrap().execute(sql, rusqlite::params![id, sandbox, access]).unwrap();
    };
    had("walled", true, "strict");
    had("careful", false, "strict");
    had("smart", false, "experienced_engineer");
    let go_on = |id: &str| serde_json::json!({"cwd": folder, "resume_session_id": id});
    assert!(f.starts(go_on("walled")).await.0);
    assert_eq!(f.starts(go_on("careful")).await, (false, "strict".into()));
    assert_eq!(f.starts(go_on("smart")).await, (false, "experienced_engineer".into()));
    // Whoever goes on with it may ask more often, and never less.
    let with = |id: &str, access: &str| serde_json::json!({"cwd": folder, "resume_session_id": id, "trust_mode": access});
    had("careful-2", false, "strict");
    had("smart-2", false, "experienced_engineer");
    assert_eq!(f.starts(with("careful-2", "smart")).await.1, "strict");
    assert_eq!(f.starts(with("smart-2", "ask")).await.1, "ask");
    assert_eq!(f.starts(with("never-in-work", "smart")).await.1, "experienced_engineer");
}

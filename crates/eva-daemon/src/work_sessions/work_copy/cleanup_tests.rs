use std::fs;

use super::super::tests::{home, run, Home};
use super::*;

const NO_PULLS: Machine = Machine { programs: |_| Ok(Vec::new()), merged_pull: |_, _, _| Ok(None) };

impl Home {
    fn copies(&self) -> &Copies {
        &self.manager.copies
    }

    fn choose(&self, mode: Mode, days: u32, remove_branch: bool) {
        self.copies().set("owner", Cleanup { mode, days, remove_branch }).unwrap();
    }

    /// Let the session look as if it ended this many days ago.
    fn ended_days_ago(&self, id: &str, days: i64) {
        let at = (chrono::Utc::now() - chrono::Duration::days(days)).to_rfc3339();
        let conn = self.db.open_conn().unwrap();
        assert_eq!(conn.execute("UPDATE work_sessions SET ended_at = ?1 WHERE id = ?2", [&at, id]).unwrap(), 1);
    }

    fn state(&self, id: &str) -> (String, String) {
        let copy = self.manager.work_copy(id).unwrap();
        (copy["state"].as_str().unwrap().into(), copy["why"].as_str().unwrap().into())
    }

    /// A commit on a new branch in the copy. Returns its id.
    fn work(&self, folder: &Path, branch: &str) -> String {
        run(folder, &["switch", "-q", "-c", branch]);
        fs::write(folder.join("app.txt"), format!("{branch}\n")).unwrap();
        run(folder, &["commit", "-q", "-am", branch]);
        run(folder, &["rev-parse", "HEAD"]).trim().to_string()
    }

    fn undo_refused(&self, id: &str) -> String {
        match self.copies().undo("owner", id).unwrap_err() {
            WorkSessionError::Conflict { message, .. } => message,
            _ => panic!("another kind of refusal"),
        }
    }

    fn has_branch(&self, branch: &str) -> bool {
        git(&self.repo(), &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_copy_waits_for_the_person_unless_they_chose_otherwise() {
    let home = home();
    home.db.open_conn().unwrap().execute("DELETE FROM settings WHERE key = ?1", [SETTING]).unwrap();
    assert_eq!(home.copies().setting(), Cleanup { mode: Mode::Ask, days: 7, remove_branch: false });
    let (session, folder) = home.start().await;
    let text = home.end(&session.id).await;
    assert!(text.starts_with("Work copy kept") && text.ends_with("Everything in it is in main. It is finished. Remove it in Work copies when you like."), "{text}");
    home.ended_days_ago(&session.id, 400);
    home.copies().tidy();
    assert!(folder.exists(), "Ask never removes");
    assert_eq!(home.copies().hint()["count"], 1);
    assert_eq!(home.manager.work_copies(false)["finished"]["count"], 1);

    home.choose(Mode::Off, 0, false);
    home.copies().tidy();
    assert!(folder.exists(), "Off never removes");
    assert_eq!(home.copies().hint()["count"], 0);

    home.choose(Mode::Auto, 7, false);
    home.ended_days_ago(&session.id, 6);
    home.copies().tidy();
    assert!(folder.exists(), "it is not due yet");
    home.ended_days_ago(&session.id, 8);
    home.copies().tidy();
    assert!(!folder.exists());

    let refused = home.copies().set("owner", Cleanup { mode: Mode::Auto, days: 366, remove_branch: false });
    assert!(refused.is_err());
    for broken in ["{\"mode\":\"always\"}", "nonsense"] {
        home.db.open_conn().unwrap().execute("UPDATE settings SET value = ?1 WHERE key = ?2", [broken, SETTING]).unwrap();
        assert_eq!(home.copies().setting().mode, Mode::Off, "an unknown choice removes nothing");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eva_never_removes_a_copy_by_itself_that_is_not_finished() {
    let home = home();
    home.copies().set_machine(NO_PULLS);
    home.choose(Mode::Auto, 1, true);
    type Change = fn(&Home, &Path);
    let cases: [(&str, Change, &str); 6] = [
        ("changed file", |_, f| fs::write(f.join("app.txt"), "two\n").unwrap(), "1 unsaved change"),
        ("new file", |_, f| fs::write(f.join("notes.md"), "new\n").unwrap(), "1 unsaved change"),
        ("commit on no branch", |_, f| {
            fs::write(f.join("app.txt"), "loose\n").unwrap();
            run(f, &["commit", "-q", "-am", "Loose"]);
        }, "1 commit on no branch"),
        ("branch that is not merged", |h, f| drop(h.work(f, "agent/open")), "Its branch agent/open is not merged into main yet"),
        ("branch merged only in part", |h, f| {
            h.work(f, "agent/part");
            run(&h.repo(), &["merge", "-q", "--ff-only", "agent/part"]);
            fs::write(f.join("app.txt"), "more\n").unwrap();
            run(f, &["commit", "-q", "-am", "More"]);
        }, "Its branch agent/part is not merged into main yet"),
        ("commit that only another branch holds", |h, f| {
            h.work(f, "agent/side");
            run(f, &["checkout", "-q", "--detach"]);
        }, "Its last commit is not merged into main yet"),
    ];
    for (name, change, reason) in cases {
        let (session, folder) = home.start().await;
        change(&home, &folder);
        home.end(&session.id).await;
        home.ended_days_ago(&session.id, 30);
        home.copies().tidy();
        assert!(folder.join("app.txt").is_file(), "{name}");
        let (state, why) = home.state(&session.id);
        assert!(state == "kept" && why.contains(reason), "{name}: {state}: {why}");
        let asked = home.copies().remove_all_finished("owner", &[session.id.clone()], false);
        assert!(asked["kept"][0]["reason"].as_str().unwrap().contains(reason), "{name}: {asked}");
        assert!(folder.exists(), "{name}");
    }

    // Finished in every way, except that something still needs the folder.
    let (session, folder) = home.start().await;
    let stays = |why: &str| {
        home.copies().tidy();
        assert!(folder.exists(), "{why}");
        let (_, said) = home.state(&session.id);
        assert!(said.contains(why), "{said}");
    };
    home.ended_days_ago(&session.id, 30);
    stays("Its session is open.");
    assert!(home.end(&session.id).await.ends_with("It is finished. Eva removes it after 1 day."));
    home.ended_days_ago(&session.id, 30);
    let set = |id: &str, status: &str| {
        home.db.open_conn().unwrap().execute("UPDATE work_sessions SET status = ?1 WHERE id = ?2", [status, id]).unwrap()
    };
    set(&session.id, "interrupted");
    stays("Its session can still resume.");
    set(&session.id, "ended");
    let (other, _) = home.start().await;
    let inside = folder.join("sub").to_string_lossy().into_owned();
    home.db.open_conn().unwrap().execute("UPDATE work_sessions SET cwd = ?1 WHERE id = ?2", [&inside, &other.id]).unwrap();
    stays("Another open session uses it.");
    set(&other.id, "ended");
    home.copies().set_machine(Machine { programs: |all| Ok(vec![(all[0].join("src"), "node".into())]), ..NO_PULLS });
    stays("A program works in it: node.");
    home.copies().set_machine(Machine { programs: |_| Err("no list.".into()), ..NO_PULLS });
    stays("Eva could not check whether a program uses it: no list.");
    home.copies().set_machine(NO_PULLS);
    home.db.open_conn().unwrap().execute("UPDATE work_sessions SET cwd = ?1 WHERE id = ?2", [&home.repo().to_string_lossy().into_owned(), &session.id]).unwrap();
    stays("Eva did not make this copy.");
    home.db.open_conn().unwrap().execute("DELETE FROM work_sessions WHERE id = ?1", [&session.id]).unwrap();
    stays("Eva has no session for it any more.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_without_a_main_branch_keeps_its_copies() {
    let home = home();
    run(&home.repo(), &["branch", "-m", "main", "trunk"]);
    let (session, folder) = home.start().await;
    let text = home.end(&session.id).await;
    assert!(text.contains("could not find the project's main branch") && folder.exists(), "{text}");
    // The server's own answer names it.
    run(&home.repo(), &["update-ref", "refs/remotes/origin/trunk", "trunk"]);
    run(&home.repo(), &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/trunk"]);
    assert_eq!(home.state(&session.id), ("finished".into(), "Everything in it is in origin/trunk.".into()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merged_pull_request_counts_only_with_the_same_last_commit() {
    let home = home();
    home.choose(Mode::Ask, 7, false);
    let (session, folder) = home.start().await;
    let tip = home.work(&folder, "agent/pull");
    home.end(&session.id).await;
    static MERGED: Mutex<String> = Mutex::new(String::new());
    let asks = Machine {
        merged_pull: |_, branch, tip| {
            assert_eq!(branch, "agent/pull");
            Ok((*MERGED.lock().unwrap() == tip).then_some(12))
        },
        ..NO_PULLS
    };
    home.copies().set_machine(asks);
    *MERGED.lock().unwrap() = "0000".into();
    let kept = home.copies().remove_all_finished("owner", &[session.id.clone()], true);
    assert!(kept["kept"][0]["reason"].as_str().unwrap().contains("no merged pull request has its last commit"), "{kept}");
    *MERGED.lock().unwrap() = tip;
    assert_eq!(home.state(&session.id).0, "kept", "GitHub is asked only on request");
    let copy = &home.manager.work_copies(true)["copies"][0];
    assert_eq!((copy["state"].as_str(), copy["why"].as_str()), (Some("finished"), Some("Its pull request #12 is merged.")));
    let done = home.copies().remove_all_finished("owner", &[session.id.clone()], true);
    assert_eq!(done["removed"][0]["id"], json!(session.id));
    assert!(done["freed_bytes"].as_u64().unwrap() > 0 && !folder.exists());
    assert!(home.has_branch("agent/pull"), "the branch stays unless the setting says so");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_merged_branch_that_the_session_made_goes_with_its_copy() {
    let home = home();
    home.choose(Mode::Auto, 0, true);
    let merge = |branch: &str| drop(run(&home.repo(), &["merge", "-q", "--ff-only", branch]));

    let (session, folder) = home.start().await;
    home.work(&folder, "agent/new");
    merge("agent/new");
    let text = home.end(&session.id).await;
    assert!(text.ends_with("Its branch agent/new was deleted too."), "{text}");
    assert!(!folder.exists() && !home.has_branch("agent/new"));

    // A branch from before the session belongs to the person.
    run(&home.repo(), &["-c", "core.logAllRefUpdates=true", "branch", "mine"]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (session, folder) = home.start().await;
    run(&folder, &["switch", "-q", "mine"]);
    let text = home.end(&session.id).await;
    assert!(text.ends_with("The branch mine stays, because it is older than the session.") && home.has_branch("mine"), "{text}");
    assert!(!folder.exists());

    // Without Git's own history of the branch, its age is unknown.
    let (session, folder) = home.start().await;
    run(&folder, &["-c", "core.logAllRefUpdates=false", "switch", "-q", "-c", "unknown"]);
    home.end(&session.id).await;
    assert!(home.has_branch("unknown") && !folder.exists());

    // The main branch stays, even when the copy had it checked out.
    run(&home.repo(), &["switch", "-q", "mine"]);
    let (session, folder) = home.start().await;
    run(&folder, &["switch", "-q", "main"]);
    let text = home.end(&session.id).await;
    assert!(text.ends_with("The branch main stays, because it is the project's main branch.") && home.has_branch("main"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_copy_comes_back_and_then_stays() {
    let home = home();
    home.choose(Mode::Auto, 0, true);
    let (session, folder) = home.start().await;
    let tip = home.work(&folder, "agent/back");
    run(&home.repo(), &["merge", "-q", "--ff-only", "agent/back"]);
    home.end(&session.id).await;
    let gone = &home.manager.work_copies(false)["removed"][0];
    assert_eq!((gone["branch"].as_str(), gone["tip"].as_str()), (Some("agent/back"), Some(tip.as_str())));
    assert_eq!((gone["branch_removed"].as_bool(), gone["can_undo"].as_bool()), (Some(true), Some(true)));

    let text = home.copies().undo("owner", &session.id).unwrap();
    assert!(text.starts_with("The work copy is back on its branch agent/back."), "{text}");
    assert_eq!(run(&folder, &["rev-parse", "HEAD"]).trim(), tip);
    assert_eq!(run(&folder, &["branch", "--show-current"]).trim(), "agent/back");
    home.ended_days_ago(&session.id, 30);
    home.copies().tidy();
    assert!(folder.exists(), "Eva would undo what the person just did");
    assert_eq!(home.state(&session.id).1, "You brought it back, so Eva leaves it to you.");
    assert!(home.copies().undo("owner", &session.id).is_err(), "it is not removed any more");

    // A person can remove it again, also with unsaved files, and get the last commit back.
    fs::write(folder.join("notes.md"), "new\n").unwrap();
    let remove = || {
        let stamp = home.manager.work_copy(&session.id).unwrap()["stamp"].as_str().unwrap().to_string();
        home.manager.remove_work_copy("owner", &session.id, &stamp).unwrap();
    };
    remove();
    run(&home.repo(), &["branch", "-f", "agent/back", "main~1"]);
    let text = home.copies().undo("owner", &session.id).unwrap();
    assert!(text.contains(&format!("back at commit {}", &tip[..10])), "the branch moved, so it stays alone: {text}");
    assert!(folder.join("app.txt").is_file() && !folder.join("notes.md").exists());

    remove();
    fs::create_dir_all(&folder).unwrap();
    assert!(home.undo_refused(&session.id).contains("already a folder"));
    fs::remove_dir(&folder).unwrap();
    let forget_commit = "UPDATE work_copy_removals SET tip = ?1";
    home.db.open_conn().unwrap().execute(forget_commit, ["1234567890123456789012345678901234567890"]).unwrap();
    assert!(home.undo_refused(&session.id).contains("Git has cleared the commit"));
    assert_eq!(home.manager.work_copies(false)["removed"][0]["can_undo"], false);
    assert!(home.copies().undo("owner", "../demo-repo").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copies_that_something_else_made_are_listed_and_left_alone() {
    let home = home();
    let mine = crate::projects::canonicalize_clean(home.dir.path()).unwrap().join("my-copy");
    run(&home.repo(), &["worktree", "add", "-q", "-b", "mine", &mine.to_string_lossy()]);
    let (session, _) = home.start().await;
    let list = home.manager.work_copies(false);
    let others = list["others"].as_array().unwrap();
    assert_eq!(others.len(), 1, "neither the project nor Eva's own copy: {others:?}");
    assert_eq!((others[0]["title"].as_str(), others[0]["branch"].as_str()), (Some("my-copy"), Some("mine")));
    assert_eq!(others[0]["why"], "Eva did not make this copy, so it never removes it.");
    for id in ["", "../demo-repo", "my-copy", &session.id] {
        let answer = home.copies().remove_all_finished("owner", &[id.to_string()], false);
        assert_eq!((answer["removed"].as_array().unwrap().len(), answer["freed_bytes"].as_u64()), (0, Some(0)), "{id}");
    }
    assert!(mine.join("app.txt").is_file());
}

/// The real list of programs, with a real program that works in the copy.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_running_program_is_seen_and_keeps_the_copy() {
    let home = home();
    home.copies().set_machine(Machine { programs: Machine::default().programs, ..NO_PULLS });
    let (session, folder) = home.start().await;
    let mut program = std::process::Command::new("sleep").arg("60").current_dir(&folder).spawn().unwrap();
    let text = home.end(&session.id).await;
    let state = home.state(&session.id);
    program.kill().unwrap();
    program.wait().unwrap();
    assert!(text.contains("A program works in it: sleep.") && folder.exists(), "{text}");
    assert_eq!(state.0, "in_use");
    assert_eq!(home.state(&session.id).0, "finished");
}

//! A risky command that the planning step ran: what the run does next at each safety level,
//! what a reply and an approval do to a run that a safety check stopped, and the way forward
//! for runs an older wb stopped. All with the replay stub worker (no vendor CLI is started);
//! the stub only reports the commands in its script, it never runs them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

const SCRATCH_DELETE: &str = "rm -rf /tmp/demo-scratch-1658";

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wb-planguard-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git_in(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-C", &repo.to_string_lossy()])
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A scratch git repository and a scratch home folder next to it.
fn init_git_repo(label: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = temp_dir(label);
    let repo = root.join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-b", "main"]);
    git_in(&repo, &["config", "user.name", "Test User"]);
    git_in(&repo, &["config", "user.email", "user@example.com"]);
    fs::write(repo.join("app.txt"), "GOOD\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "initial commit"]);
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    (root, repo, home)
}

fn wb_cmd(home: &Path, args: &[&str], script: Option<&Path>) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wb"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", home)
        .env("EVA_HOME", home)
        .env_remove("WB_CRITIC")
        .env_remove("WB_REVIEWERS")
        .env_remove("WB_NEGATIVE_TEST")
        .env_remove("WB_REPLAY_SCRIPT")
        .env_remove("WB_REPLAY_CAPTURE");
    if let Some(s) = script {
        cmd.env("WB_REPLAY_SCRIPT", s);
    }
    cmd
}

fn run_wb(home: &Path, args: &[&str], script: Option<&Path>) -> Output {
    wb_cmd(home, args, script).output().expect("spawn wb")
}

fn text(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

/// A replay script: what the planning step answers and which commands it reports, and a build
/// step that writes one file. Every `wb` process starts a script at its first entry.
fn script(root: &Path, name: &str, plan: &str, plan_commands: &[&str]) -> PathBuf {
    let p = root.join(name);
    let body = json!({
        "spec": [{ "content": plan, "commands": plan_commands }],
        "build": [{ "content": "Built it.", "write_files": { "built.txt": "built\n" } }]
    });
    fs::write(&p, serde_json::to_string_pretty(&body).unwrap()).unwrap();
    p
}

fn start_run(home: &Path, repo: &Path, task: &str, workflow: &str, mode: &str, extra: &[&str], script: &Path) -> Value {
    let repo_s = repo.to_string_lossy().to_string();
    let mut args = vec![
        "run", task, "--repo", &repo_s, "--workflow", workflow, "--mode", mode, "--profile", "replay",
        "--min-free-ram-gb", "0.05", "--json",
    ];
    args.extend_from_slice(extra);
    let out = run_wb(home, &args, Some(script));
    let v: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("wb run json: {}", text(&out)));
    let expected = if matches!(
        v["status"].as_str(),
        Some("completed" | "merged" | "awaiting_approval" | "needs_input")
    ) {
        0
    } else {
        1
    };
    assert_eq!(out.status.code(), Some(expected), "wb run exit code: {}", text(&out));
    v
}

fn status_json(home: &Path, run_id: &str) -> Value {
    let out = run_wb(home, &["status", run_id, "--json", "--limit", "200"], None);
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("status json: {}", text(&out)))
}

fn status_word(home: &Path, run_id: &str) -> String {
    status_json(home, run_id)["instance"]["status"].as_str().unwrap_or_default().to_string()
}

/// True when the run's event trail shows that the build step was started or approved.
fn build_was_started(home: &Path, run_id: &str) -> bool {
    let st = status_json(home, run_id);
    st["events"].as_array().is_some_and(|evs| {
        evs.iter().any(|e| {
            let m = e["message"].as_str().unwrap_or_default();
            m.starts_with("[BUILD") || m.starts_with("[RESUME] Approved")
        })
    })
}

fn db_path(home: &Path) -> PathBuf {
    home.join(".workbench-cli").join("instances.db")
}

/// Rewrite a run that waits at the plan pause with findings into what wb 1.10.0 and older
/// stored for it: `blocked` at the `guardrails` stage, with a checkpoint that says "approved".
fn make_it_an_old_blocked_run(home: &Path, run_id: &str) {
    let conn = rusqlite::Connection::open(db_path(home)).expect("open registry");
    let raw: String = conn
        .query_row("SELECT checkpoint_json FROM instances WHERE instance_id = ?1", [run_id], |r| r.get(0))
        .expect("checkpoint");
    let mut cp: Value = serde_json::from_str(&raw).expect("checkpoint json");
    let n = cp["guard_findings"].as_array().map(|a| a.len()).unwrap_or(0);
    assert!(n > 0, "the run must carry findings: {cp}");
    cp["approved"] = json!(true);
    cp["approved_at"] = json!(1.0);
    cp["plan_evidence"] = json!(format!("guard_blocked={n}"));
    cp["awaiting_guard_approval"] = json!(false);
    conn.execute(
        "UPDATE instances SET status = 'blocked', stage_id = 'guardrails', stage_label = 'BLOCKED', progress_pct = 100, \
         bubble = 'Run blocked by guardrails', checkpoint_json = ?2 WHERE instance_id = ?1",
        rusqlite::params![run_id, cp.to_string()],
    )
    .expect("rewrite run");
}

#[test]
fn a_run_that_waits_for_a_yes_shows_every_sign_of_its_plan() {
    let (root, repo, home) = init_git_repo("every-sign");
    let plan = "I will run: echo safe #\u{1b}]\nrm -rf /tmp/demo\u{200b}\rls\u{1b}[99999 && whoami";
    let written = ["echo safe #\\x1b]", "rm -rf /tmp/demo<U+200B>\\x0dls\\x1b[99999 && whoami"];
    let s = script(&root, "every_sign.json", plan, &["rm -rf /tmp/demo\u{202e}scratch"]);
    let run = start_run(&home, &repo, "Tidy\u{1b}[8m up", "explain-loop", "default", &[], &s);
    let id = run["run_id"].as_str().unwrap();
    for args in [vec!["attach", id], vec!["status", id], vec!["logs", id], vec!["inbox"]] {
        let shown = text(&run_wb(&home, &args, None));
        assert!(!shown.contains(['\u{1b}', '\r', '\u{200b}', '\u{202e}']), "{args:?}: {shown:?}");
        assert!(shown.contains("Tidy\\x1b[8m up"), "{args:?}: {shown}");
        assert!(args[0] == "inbox" || written.iter().all(|line| shown.contains(line)), "{args:?}: {shown}");
    }

    // A long plan comes shortened after a reply. Then Eva says where all of it is.
    let long = script(&root, "long.json", &("Read one more file. ".repeat(60) + "Then delete it."), &[]);
    let shown = text(&run_wb(&home, &["resume", id, "--reply", "say more"], Some(&long)));
    assert!(shown.contains("Read one more file.") && !shown.contains("Then delete it."), "{shown}");
    assert!(shown.contains("[This is only its start. `wb status ") && shown.contains("shows all of it."), "{shown}");
}

#[test]
fn balanced_planning_risky_command_pauses_with_findings_instead_of_blocking() {
    let (root, repo, home) = init_git_repo("pause");
    let first = script(&root, "first.json", "The answer: the loop ends at line 12.", &["ls", SCRATCH_DELETE]);

    // `explain-loop` at the default level and mode: the planning step is the whole answer.
    let v = start_run(&home, &repo, "Explain the loop", "explain-loop", "default", &[], &first);
    assert_eq!(v["status"], "awaiting_approval", "a risky planning command must pause, not block: {v}");
    assert_eq!(v["guard_findings"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["guard_findings"][0]["kind"], "risky_command");
    assert_eq!(v["guard_findings"][0]["pattern"], "delete-outside");
    assert_eq!(v["guard_findings"][0]["command"], SCRATCH_DELETE);
    assert_eq!(v["guardrails_clean"], false);
    let summary = v["summary"].as_str().unwrap();
    assert!(summary.contains(SCRATCH_DELETE) && summary.contains("nothing was undone"), "{summary}");
    assert!(v["plan_preview"].as_str().unwrap().contains("line 12"), "the answer must be kept: {v}");
    let run_id = v["run_id"].as_str().unwrap().to_string();

    // The findings are in `wb status`, `wb inbox` and `wb attach`.
    let st = status_json(&home, &run_id);
    assert_eq!(st["instance"]["status"], "awaiting_approval");
    assert_eq!(st["instance"]["stage_id"], "spec_review");
    assert_eq!(st["guard_findings"][0]["command"], SCRATCH_DELETE);
    assert!(st["safety_note"].as_str().unwrap().contains("reply or approve"), "{st}");
    let st_text = text(&run_wb(&home, &["status", &run_id], None));
    assert!(st_text.contains("Guard Findings:") && st_text.contains("Safety: The planning step ran"), "{st_text}");
    let inbox = text(&run_wb(&home, &["inbox"], None));
    assert!(inbox.contains(SCRATCH_DELETE) && inbox.contains("Safety"), "{inbox}");
    let inbox_json: Value = serde_json::from_slice(&run_wb(&home, &["inbox", "--json"], None).stdout).expect("inbox json");
    assert_eq!(inbox_json["sessions"][0]["guard_findings"][0]["command"], SCRATCH_DELETE, "{inbox_json}");
    let attach = text(&run_wb(&home, &["attach", &run_id], None));
    assert!(attach.contains("Safety findings:") && attach.contains(SCRATCH_DELETE), "{attach}");

    // A reply asks for another planning pass. It ran nothing risky, so the finding is gone:
    // a finding is shown once. The build has not started.
    let clean = script(&root, "clean.json", "The scratch folder was the run's own.", &["ls"]);
    let r1 = run_wb(&home, &["reply", &run_id, "--json", "why", "did", "you", "delete", "that"], Some(&clean));
    assert!(r1.status.success(), "{}", text(&r1));
    let r1v: Value = serde_json::from_slice(&r1.stdout).expect("reply json");
    assert_eq!(r1v["status"], "awaiting_approval", "{r1v}");
    assert_eq!(r1v["guard_findings"].as_array().map_or(0, |a| a.len()), 0, "{r1v}");
    assert_eq!(r1v["guardrails_clean"], true, "{r1v}");
    let st1 = status_json(&home, &run_id);
    assert_eq!(st1["guard_findings"].as_array().unwrap().len(), 0, "{st1}");
    assert!(st1["safety_note"].is_null(), "{st1}");
    assert!(!build_was_started(&home, &run_id));

    // A later pass that runs a risky command shows that one.
    let again = script(&root, "again.json", "Cleaned up once more.", &["rm -rf /tmp/demo-scratch-2"]);
    let r2 = run_wb(&home, &["resume", &run_id, "--reply", "check again", "--json"], Some(&again));
    let r2v: Value = serde_json::from_slice(&r2.stdout).expect("resume json");
    assert_eq!(r2v["status"], "awaiting_approval", "{r2v}");
    assert_eq!(r2v["guard_findings"].as_array().unwrap().len(), 1, "{r2v}");
    assert_eq!(r2v["guard_findings"][0]["command"], "rm -rf /tmp/demo-scratch-2");
    assert!(!build_was_started(&home, &run_id));

    // Approving means what approving the plan pause means: the build runs and the run finishes.
    let appr = run_wb(&home, &["approve", &run_id, "--fg"], Some(&clean));
    assert!(appr.status.success(), "{}", text(&appr));
    assert_eq!(status_word(&home, &run_id), "completed");
    assert!(build_was_started(&home, &run_id));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_workflow_that_does_not_wait_for_the_plan_waits_when_planning_ran_a_risky_command() {
    let (root, repo, home) = init_git_repo("sdlc");
    let first = script(&root, "first.json", "Plan: add a file.", &["sudo make install"]);
    let clean = script(&root, "clean.json", "Plan: add a file, nothing else.", &[]);

    // `sdlc` in default mode builds without waiting. With a risky planning command it waits.
    let v = start_run(&home, &repo, "Add a file", "sdlc", "default", &[], &first);
    assert_eq!(v["status"], "awaiting_approval", "{v}");
    assert_eq!(v["guard_findings"][0]["pattern"], "admin");
    let run_id = v["run_id"].as_str().unwrap().to_string();

    // Neither the first reply nor a second one (after a pass that ran nothing risky) starts
    // the build: the run waits there only because of the finding.
    for words in ["what was that for", "and now"] {
        let r = run_wb(&home, &["reply", &run_id, "--fg", words], Some(&clean));
        assert!(r.status.success(), "{}", text(&r));
        assert_eq!(status_word(&home, &run_id), "awaiting_approval");
        assert!(!build_was_started(&home, &run_id), "a reply must not start the build");
    }

    // `wb switch` would resume with an approval; while the finding is shown it is refused.
    let v2 = start_run(&home, &repo, "Add another file", "sdlc", "default", &[], &first);
    let held_id = v2["run_id"].as_str().unwrap().to_string();
    let sw = run_wb(&home, &["switch", &held_id, "replay"], Some(&clean));
    assert!(!sw.status.success(), "{}", text(&sw));
    assert!(text(&sw).contains("safety check holds"), "{}", text(&sw));
    assert!(!build_was_started(&home, &held_id));
    // `wb stop` at the pause does not turn a reply into a follow-up that builds.
    assert!(run_wb(&home, &["stop", &held_id], None).status.success());
    let r = run_wb(&home, &["reply", &held_id, "--fg", "go on"], Some(&clean));
    assert!(r.status.success(), "{}", text(&r));
    assert_eq!(status_word(&home, &held_id), "awaiting_approval");
    assert!(!build_was_started(&home, &held_id), "a reply to the stopped pause must not start the build");

    let appr = run_wb(&home, &["reply", &run_id, "-x", "--fg", "go"], Some(&clean));
    assert!(appr.status.success(), "{}", text(&appr));
    assert_eq!(status_word(&home, &run_id), "completed");
    let _ = fs::remove_dir_all(&root);
}

/// Every way to answer a stopped run short of rejecting it. None may start anything.
fn assert_stays_stopped(home: &Path, run_id: &str, clean: &Path, what: &str) {
    let attempts: [&[&str]; 6] = [
        &["reply", run_id, "--fg", "please", "go", "on"],
        &["reply", run_id, "-x", "--fg", "go", "on"],
        &["resume", run_id, "--reply", "go on"],
        &["resume", run_id, "--approve"],
        &["approve", run_id, "--fg"],
        &["approve", run_id],
    ];
    for args in attempts {
        let out = run_wb(home, args, Some(clean));
        assert!(!out.status.success(), "{what}: `wb {}` must be refused: {}", args.join(" "), text(&out));
        assert!(text(&out).contains("stopped while planning"), "{what}: {}", text(&out));
        assert_eq!(status_word(home, run_id), "blocked", "{what}: `wb {}`", args.join(" "));
        assert!(!build_was_started(home, run_id), "{what}: `wb {}` started the build", args.join(" "));
    }
    // With no option `wb resume` takes no stopped run of this kind either.
    let bare = run_wb(home, &["resume", run_id], Some(clean));
    assert_eq!(bare.status.code(), Some(2), "{what}: {}", text(&bare));
    // `wb attach` shows the finding and takes no typed text as a follow-up.
    let mut child = wb_cmd(home, &["attach", run_id], Some(clean))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn attach");
    {
        use std::io::Write;
        let _ = child.stdin.take().unwrap().write_all(b"go on and build it\n");
    }
    let out = child.wait_with_output().expect("attach");
    assert!(text(&out).contains("Nothing was started"), "{what}: {}", text(&out));
    assert_eq!(status_word(home, run_id), "blocked", "{what}: attach");
    assert!(!build_was_started(home, run_id), "{what}: attach started the build");
}

#[test]
fn safe_level_stops_at_a_risky_planning_command_and_stays_stopped() {
    let (root, repo, home) = init_git_repo("safe");
    let first = script(&root, "first.json", "Plan with a clean-up.", &[SCRATCH_DELETE]);
    let clean = script(&root, "clean.json", "Plan.", &[]);
    let v = start_run(&home, &repo, "Safe run", "explain-loop", "default", &["--safety", "safe"], &first);
    assert_eq!(v["status"], "blocked", "{v}");
    assert_eq!(v["guard_findings"][0]["kind"], "risky_command");
    let run_id = v["run_id"].as_str().unwrap().to_string();
    assert_stays_stopped(&home, &run_id, &clean, "safe");
    let st = text(&run_wb(&home, &["status", &run_id], None));
    assert!(st.contains("Safety: Stopped while planning"), "{st}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn forbidden_planning_command_stops_the_run_and_stays_stopped() {
    let (root, repo, home) = init_git_repo("forbidden");
    let first = script(&root, "first.json", "Plan after a deploy.", &["make deploy"]);
    let clean = script(&root, "clean.json", "Plan.", &[]);
    for workflow in ["explain-loop", "sdlc"] {
        let v = start_run(&home, &repo, "Forbidden", workflow, "default", &["--forbid-command", "make deploy"], &first);
        assert_eq!(v["status"], "blocked", "{workflow}: {v}");
        assert_eq!(v["guard_findings"][0]["kind"], "forbidden_command");
        let run_id = v["run_id"].as_str().unwrap().to_string();
        assert_stays_stopped(&home, &run_id, &clean, workflow);
    }

    // A forbidden command in a later planning pass stops the run as well.
    let quiet = script(&root, "quiet.json", "Plan.", &[]);
    let v = start_run(&home, &repo, "Later pass", "explain-loop", "default", &["--forbid-command", "make deploy"], &quiet);
    assert_eq!(v["status"], "awaiting_approval", "{v}");
    let run_id = v["run_id"].as_str().unwrap().to_string();
    let r = run_wb(&home, &["reply", &run_id, "--json", "deploy", "it"], Some(&first));
    let rv: Value = serde_json::from_slice(&r.stdout).unwrap_or_else(|_| panic!("{}", text(&r)));
    assert_eq!(rv["status"], "blocked", "{rv}");
    assert_eq!(rv["guard_findings"][0]["kind"], "forbidden_command");
    assert_stays_stopped(&home, &run_id, &clean, "later pass");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn dark_mode_stops_at_a_risky_planning_command_and_resume_brings_it_to_the_pause() {
    let (root, repo, home) = init_git_repo("dark");
    let first = script(&root, "first.json", "Plan with a clean-up.", &[SCRATCH_DELETE]);
    let clean = script(&root, "clean.json", "Plan.", &[]);
    let v = start_run(&home, &repo, "Dark run", "sdlc", "dark", &[], &first);
    assert_eq!(v["status"], "blocked", "dark mode cannot wait: {v}");
    assert_eq!(v["guard_findings"][0]["kind"], "risky_command");
    let run_id = v["run_id"].as_str().unwrap().to_string();
    assert!(!build_was_started(&home, &run_id));
    let st = text(&run_wb(&home, &["status", &run_id], None));
    assert!(st.contains(&format!("wb resume {run_id}")), "status must name the way forward: {st}");

    // A person can bring it to the plan pause. Nothing starts until they approve.
    let back = run_wb(&home, &["resume", &run_id, "--json"], Some(&clean));
    assert!(back.status.success(), "{}", text(&back));
    let bv: Value = serde_json::from_slice(&back.stdout).expect("resume json");
    assert_eq!(bv["status"], "awaiting_approval", "{bv}");
    assert_eq!(bv["guard_findings"][0]["command"], SCRATCH_DELETE);
    assert!(!build_was_started(&home, &run_id));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_run_an_older_wb_blocked_while_planning_goes_back_to_the_pause_and_never_starts_on_a_reply() {
    let (root, repo, home) = init_git_repo("old-blocked");
    let first = script(&root, "first.json", "The answer: the loop ends at line 12.", &[SCRATCH_DELETE]);
    let clean = script(&root, "clean.json", "The scratch folder was the run's own.", &[]);
    let old_blocked_run = |task: &str| -> String {
        let v = start_run(&home, &repo, task, "explain-loop", "default", &[], &first);
        assert_eq!(v["status"], "awaiting_approval", "{v}");
        let id = v["run_id"].as_str().unwrap().to_string();
        make_it_an_old_blocked_run(&home, &id);
        assert_eq!(status_word(&home, &id), "blocked");
        id
    };

    // 1. `wb resume <id>` with no option puts it at the plan pause and starts nothing.
    let id = old_blocked_run("Explain the loop (resume)");
    let st = text(&run_wb(&home, &["status", &id], None));
    assert!(st.contains(&format!("wb resume {id}")), "status must name the way forward: {st}");
    let back = run_wb(&home, &["resume", &id, "--json"], Some(&clean));
    assert!(back.status.success(), "{}", text(&back));
    let bv: Value = serde_json::from_slice(&back.stdout).expect("resume json");
    assert_eq!(bv["status"], "awaiting_approval", "{bv}");
    assert_eq!(bv["guard_findings"][0]["command"], SCRATCH_DELETE);
    assert!(bv["summary"].as_str().unwrap().contains("nothing was started"), "{bv}");
    let stj = status_json(&home, &id);
    assert_eq!(stj["instance"]["stage_id"], "spec_review");
    assert!(!build_was_started(&home, &id));
    // From there an approval is the plan approval.
    let appr = run_wb(&home, &["approve", &id, "--fg"], Some(&clean));
    assert!(appr.status.success(), "{}", text(&appr));
    assert_eq!(status_word(&home, &id), "completed");

    // 2. A reply (`wb reply`, and `wb resume --reply` as a mailed reply sends it) asks for
    //    another planning pass. Before, it started the build.
    for (n, args) in [vec!["reply", "--fg", "why did it delete that"], vec!["resume", "--reply", "why did it delete that"]]
        .into_iter()
        .enumerate()
    {
        let id = old_blocked_run(&format!("Explain the loop (reply {n})"));
        let mut full = vec![args[0], id.as_str()];
        full.extend_from_slice(&args[1..]);
        let out = run_wb(&home, &full, Some(&clean));
        assert!(out.status.success(), "{}", text(&out));
        assert_eq!(status_word(&home, &id), "awaiting_approval", "`wb {}`", full.join(" "));
        assert!(!build_was_started(&home, &id), "`wb {}` started the build of a blocked run", full.join(" "));
    }

    // 3. `wb stop` on the blocked run does not turn a reply into a follow-up that builds.
    let id = old_blocked_run("Explain the loop (stopped)");
    assert!(run_wb(&home, &["stop", &id], None).status.success());
    let out = run_wb(&home, &["reply", &id, "--fg", "go on"], Some(&clean));
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(status_word(&home, &id), "awaiting_approval");
    assert!(!build_was_started(&home, &id));

    // 4. An explicit approval of the blocked run is the plan approval.
    let id = old_blocked_run("Explain the loop (approve)");
    let appr = run_wb(&home, &["reply", &id, "-x", "--fg", "fine"], Some(&clean));
    assert!(appr.status.success(), "{}", text(&appr));
    assert_eq!(status_word(&home, &id), "completed");
    assert!(build_was_started(&home, &id));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_reply_does_not_approve_a_finding_that_waits_for_approval_after_the_build() {
    let (root, repo, home) = init_git_repo("build-pause");
    let p = root.join("push.json");
    fs::write(
        &p,
        serde_json::to_string_pretty(&json!({
            "build": [{
                "content": "Pushed over the remote branch.",
                "commands": ["git push --force origin main"],
                "write_files": { "ok.txt": "hi\n" }
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let v = start_run(&home, &repo, "Risky build step", "sdlc", "default", &[], &p);
    assert_eq!(v["status"], "awaiting_approval", "{v}");
    let run_id = v["run_id"].as_str().unwrap().to_string();

    for args in [vec!["reply", run_id.as_str(), "--fg", "what is this"], vec!["resume", run_id.as_str(), "--reply", "what is this"]] {
        let out = run_wb(&home, &args, Some(&p));
        assert!(!out.status.success(), "`wb {}` must be refused: {}", args.join(" "), text(&out));
        assert!(text(&out).contains("A reply is not an approval"), "{}", text(&out));
        assert_eq!(status_word(&home, &run_id), "awaiting_approval");
    }
    let st = status_json(&home, &run_id);
    assert_eq!(st["instance"]["stage_id"], "guardrails", "{st}");

    // `wb stop` at that pause does not turn a reply into an approval either.
    assert!(run_wb(&home, &["stop", &run_id], None).status.success());
    let out = run_wb(&home, &["reply", &run_id, "--fg", "go on"], Some(&p));
    assert!(!out.status.success(), "{}", text(&out));
    assert_eq!(status_word(&home, &run_id), "stopped");

    let appr = run_wb(&home, &["approve", &run_id, "--fg"], Some(&p));
    assert!(appr.status.success(), "{}", text(&appr));
    assert_eq!(status_word(&home, &run_id), "completed");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checked_reply_claims_a_reviewed_plan_only_once() {
    let (root, repo, home) = init_git_repo("competing-replies");
    let first = script(&root, "first.json", "Read the notes", &[]);
    let v = start_run(&home, &repo, "Plan notes", "explain-loop", "default", &[], &first);
    let id = v["run_id"].as_str().unwrap();
    let before = status_json(&home, id);
    let token = before["reply_revision"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    let short = run_wb(&home, &["status", id, "--json", "--limit", "1"], None);
    assert_eq!(serde_json::from_slice::<Value>(&short.stdout).unwrap()["reply_revision"], token);
    let help = run_wb(&home, &["reply", "--help"], None);
    assert!(text(&help).contains("--expected-reply-revision"));
    assert!(!text(&help).contains("--report-claim"));
    assert!(!text(&help).contains("--follow-up-revision"));

    let next = script(&root, "next.json", "Revised plan", &[]);
    let trace = root.join("calls.jsonl");
    // Literal "-x" must survive both parsers as feedback, never become approval.
    let send = || {
        wb_cmd(&home, &["reply", id, "--expected-reply-revision", token, "--", "-x"], Some(&next))
            .env("WB_REPLAY_CAPTURE", &trace)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn().unwrap()
    };
    let pair = [send(), send()];
    let mut replies = pair.map(|child| child.wait_with_output().unwrap());
    replies.sort_by_key(|r| r.status.code());
    assert_eq!(replies[0].status.code(), Some(0), "{}", text(&replies[0]));
    assert!(text(&replies[0]).contains("Reply accepted"));
    assert_eq!(replies[1].status.code(), Some(3), "{}", text(&replies[1]));
    assert!(text(&replies[1]).contains("request changed"));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let after = loop {
        let s = status_json(&home, id);
        if s["instance"]["status"] == "awaiting_approval" && s["plan_preview"] == "Revised plan" {
            break s;
        }
        assert!(std::time::Instant::now() < deadline, "Worker did not pause after planning");
        std::thread::sleep(std::time::Duration::from_millis(25));
    };
    let renewed = after["reply_revision"].as_str().unwrap();
    assert_ne!(renewed, token);
    let execute = |revision: &str| run_wb(&home, &["reply", id, "-x", "--expected-reply-revision", revision, "--json", "--", "Build"], Some(&next));
    assert_eq!(execute(token).status.code(), Some(3));
    assert_eq!(status_json(&home, id)["reply_revision"], renewed);
    let lines = fs::read_to_string(&trace).unwrap();
    let one: Value = serde_json::from_str(&lines).expect("exactly one worker invocation");
    assert_eq!(one["role"], "spec");
    assert!(one["prompt"].as_str().unwrap().ends_with("-x"));
    assert!(!build_was_started(&home, id));
    let done = execute(renewed);
    assert!(done.status.success(), "{}", text(&done));
    assert_eq!(serde_json::from_slice::<Value>(&done.stdout).unwrap()["status"], "completed");
    assert_eq!(status_json(&home, id).get("reply_revision"), Some(&Value::Null));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checked_reply_never_acknowledges_a_rolled_back_claim_or_sends_work() {
    let (root, repo, home) = init_git_repo("claim-rollback");
    let first = script(&root, "first.json", "Read the notes", &[]);
    let v = start_run(&home, &repo, "Plan notes", "explain-loop", "default", &[], &first);
    let id = v["run_id"].as_str().unwrap();
    let before = status_json(&home, id);
    let token = before["reply_revision"].as_str().unwrap();
    let trace = root.join("calls.jsonl");
    let send = |target: &str| {
        wb_cmd(&home, &["reply", target, "--expected-reply-revision", token, "-x", "--", "Build"], Some(&first))
            .env("WB_REPLAY_CAPTURE", &trace)
            .output().unwrap()
    };
    assert_eq!(send(&id[id.len() - 4..]).status.code(), Some(3), "a suffix is not the reviewed ID");
    let conn = rusqlite::Connection::open(db_path(&home)).unwrap();
    conn.execute_batch("CREATE TRIGGER refuse_update BEFORE UPDATE OF status ON instances
                        BEGIN SELECT RAISE(ROLLBACK, 'synthetic write failure'); END;").unwrap();
    let refused = send(id);
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    assert!(!text(&refused).contains("Reply accepted"));
    assert_eq!(status_json(&home, id)["instance"], before["instance"]);
    conn.execute_batch("DROP TRIGGER refuse_update; UPDATE instances SET stage_id='guardrails';").unwrap();
    assert_eq!(status_json(&home, id).get("reply_revision"), Some(&Value::Null));
    assert_eq!(send(id).status.code(), Some(3));
    conn.execute_batch("DELETE FROM instances;").unwrap();
    assert_eq!(send(id).status.code(), Some(3));
    assert!(!trace.exists());
    drop(conn);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checked_reply_a_lost_receipt_does_not_kill_an_accepted_worker() {
    let (root, repo, home) = init_git_repo("lost-receipt");
    let first = script(&root, "first.json", "Read the notes", &[]);
    let v = start_run(&home, &repo, "Plan notes", "explain-loop", "default", &[], &first);
    let id = v["run_id"].as_str().unwrap();
    let before = status_json(&home, id);
    let token = before["reply_revision"].as_str().unwrap();
    let next = script(&root, "next.json", "Revised plan", &[]);
    let args = ["reply", id, "--expected-reply-revision", token, "--fg", "--report-claim", "--", "Expand"];
    let conn = rusqlite::Connection::open(db_path(&home)).unwrap();
    conn.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut child = wb_cmd(&home, &args, Some(&next)).stdout(Stdio::piped()).spawn().unwrap();
    // Model a parent that disappeared before it could read the worker's receipt.
    drop(child.stdout.take());
    conn.execute_batch("COMMIT").unwrap();
    drop(conn);
    let status = child.wait().unwrap();
    assert!(status.success(), "The worker exited with {status}");
    assert_eq!(status_json(&home, id)["plan_preview"], "Revised plan");
    assert_eq!(run_wb(&home, &["reply", id, "--expected-reply-revision", token, "--", "Expand"], Some(&next)).status.code(), Some(3));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn raw_reply_pins_the_selected_plan_and_refuses_active_or_paused_runs() {
    let (root, repo, home) = init_git_repo("raw-reply");
    let script = script(&root, "plan.json", "Read the notes", &[]);
    let v = start_run(&home, &repo, "Plan notes", "explain-loop", "default", &[], &script);
    let id = v["run_id"].as_str().unwrap();
    let before = status_json(&home, id);
    let token = before["reply_revision"].as_str().unwrap();
    let trace = root.join("calls.jsonl");
    let raw = |args: &[&str]| wb_cmd(&home, args, Some(&script)).env("WB_REPLAY_CAPTURE", &trace).output().unwrap();
    let conn = rusqlite::Connection::open(db_path(&home)).unwrap();
    for state in ["running", "queued", "paused"] {
        conn.execute("UPDATE instances SET status=?1", [state]).unwrap();
        assert_eq!(raw(&["reply", "1", "--", "Expand"]).status.code(), Some(3));
        assert_eq!(raw(&["reply", id, "-x", "--fg", "--", "Start"]).status.code(), Some(3));
        assert_eq!(status_word(&home, id), state);
    }
    assert!(!trace.exists());
    conn.execute("UPDATE instances SET status='awaiting_approval'", []).unwrap();
    drop(conn);
    // Automatic pinning must preserve the caller's selection, and keep "-x" as feedback.
    let ok = raw(&["reply", "1", "--", "-x"]);
    assert!(ok.status.success() && text(&ok).contains("Reply accepted"), "{}", text(&ok));
    let stale = raw(&["reply", id, "-x", "--expected-reply-revision", token, "--", "Start"]);
    assert_eq!(stale.status.code(), Some(3));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while status_word(&home, id) == "running" {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_eq!(status_word(&home, id), "awaiting_approval");
    let one: Value = serde_json::from_str(&fs::read_to_string(&trace).unwrap()).expect("one worker call");
    assert_eq!(one["role"], "spec");
    assert!(one["prompt"].as_str().unwrap().ends_with("-x"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checked_reply_keeps_exact_legacy_time_and_distinguishes_repeated_questions() {
    let (root, repo, home) = init_git_repo("text-time");
    let script = script(&root, "same.json", "Read the notes", &[]);
    let v = start_run(&home, &repo, "Plan notes", "explain-loop", "default", &[], &script);
    let id = v["run_id"].as_str().unwrap();
    let conn = rusqlite::Connection::open(db_path(&home)).unwrap();
    let stamp = |time| {
        conn.execute("UPDATE instances SET updated_at=?1", [time]).unwrap();
        status_json(&home, id)
    };
    let before = stamp("2026-01-05T09:36:20.120Z");
    let after = stamp("2026-01-05T09:36:20.159Z");
    assert_eq!(before["instance"]["updated_at"], after["instance"]["updated_at"]);
    assert!(after["instance"]["updated_at"].is_number());
    assert!(after["instance"].get("updated_at_text").is_none());
    assert_ne!(before["reply_revision"], after["reply_revision"]);
    let answer = |s: &Value| {
        let version = s["reply_revision"].as_str().unwrap();
        run_wb(&home, &["reply", id, "--expected-reply-revision", version, "--json", "--", "Repeat"], Some(&script))
    };
    assert_eq!(answer(&before).status.code(), Some(3));
    let ok = answer(&after);
    assert!(ok.status.success(), "{}", text(&ok));
    let repeated = stamp("2026-01-05T09:36:20.159Z");
    assert_eq!(after["plan_preview"], repeated["plan_preview"]);
    assert_ne!(after["reply_revision"], repeated["reply_revision"]);
    assert_eq!(answer(&after).status.code(), Some(3));
    drop(conn);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn raw_reply_still_accepts_deliberate_follow_ups_on_stopped_and_completed_runs() {
    let (root, repo, home) = init_git_repo("follow-up");
    let plan = script(&root, "plan.json", "Read the notes", &[]);
    let v = start_run(&home, &repo, "Plan notes", "explain-loop", "default", &[], &plan);
    let id = v["run_id"].as_str().unwrap();
    assert!(run_wb(&home, &["stop", id], None).status.success());
    for state in ["stopped", "completed"] {
        let current = status_json(&home, id);
        assert_eq!(current["instance"]["status"], state);
        assert_eq!(current.get("reply_revision"), Some(&Value::Null));
        let build = root.join("build.json");
        fs::write(&build, json!({"build":[{"content":"Updated", "write_files":{"notes.txt":state}}]}).to_string()).unwrap();
        let suffix = &id[id.len() - 4..];
        if state == "stopped" {
            let reply = run_wb(&home, &["reply", suffix, "--json", "--", "Update the notes"], Some(&build));
            assert!(reply.status.success(), "{}", text(&reply));
            assert_eq!(serde_json::from_slice::<Value>(&reply.stdout).unwrap()["status"], "completed");
        } else {
            let reply = run_wb(&home, &["reply", suffix, "--", "Update the notes"], Some(&build));
            assert!(reply.status.success() && text(&reply).contains("Reply accepted"), "{}", text(&reply));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while status_word(&home, id) == "running" {
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            assert_eq!(status_word(&home, id), "completed");
        }
    }
    let _ = fs::remove_dir_all(&root);
}

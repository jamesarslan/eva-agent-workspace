use super::*;
use crate::{Harness, MemoryVault, PluginStore, RowStatus};
use serde_json::json;
use std::collections::BTreeSet;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};

/// Points every check at a temporary folder. No test reads the real one.
struct Fake {
    dir: PathBuf,
    alive: AtomicBool,
}

impl Fake {
    fn new(dir: &Path) -> Self {
        Self { dir: dir.into(), alive: AtomicBool::new(true) }
    }
}

impl ChromeHost for Fake {
    fn data_dir(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
    fn is_chrome(&self, pid: u32) -> bool {
        pid == 4242 && self.alive.load(Ordering::Relaxed)
    }
    fn answers(&self, port: u16) -> bool {
        ThisComputer.answers(port)
    }
}

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

#[cfg(unix)]
#[test]
fn each_missing_step_has_its_own_plain_answer_and_old_files_prove_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = Fake::new(dir.path());
    assert_eq!(check(&host), Err(Problem::NotRunning));

    // The link never resolves. Its name carries the process id.
    std::os::unix::fs::symlink("demo-host-4242", dir.path().join("SingletonLock")).unwrap();
    write(dir.path(), "Last Version", "143.0.1.2");
    assert_eq!(check(&host), Err(Problem::TooOld(143)));

    write(dir.path(), "Last Version", "144.0.1.2");
    assert_eq!(check(&host), Err(Problem::NotTurnedOn));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    write(dir.path(), "DevToolsActivePort", &format!("{port}\n/devtools/browser/demo"));
    let first = check(&host).unwrap();
    assert_eq!(check(&host), Ok(first.clone()));
    // The same port after another start is another Chrome, which asks again.
    write(dir.path(), "DevToolsActivePort", &format!("{port}\n/devtools/browser/later"));
    assert_ne!(check(&host).unwrap(), first);

    // Chrome leaves this file behind when the setting is off again.
    drop(listener);
    assert_eq!(check(&host), Err(Problem::NotTurnedOn));

    // After a crash the lock names a process that ended. An older version in
    // the same folder must not hide that Chrome is simply closed.
    host.alive.store(false, Ordering::Relaxed);
    write(dir.path(), "Last Version", "120.0.0.0");
    assert_eq!(check(&host), Err(Problem::NotRunning));
}

#[test]
fn chrome_on_windows_counts_as_open_while_its_lock_file_exists() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "lockfile", "");
    assert_eq!(check(&Fake::new(dir.path())), Err(Problem::NotTurnedOn));
}

#[test]
fn only_a_chrome_that_is_new_enough_is_suggested() {
    let dir = tempfile::tempdir().unwrap();
    let host = Fake::new(dir.path());
    assert!(!installed(&host));
    for (version, suggested) in [("143.0.1.2", false), ("144.0.1.2", true), ("not a version", false)] {
        write(dir.path(), "Last Version", version);
        assert_eq!(installed(&host), suggested, "{version}");
    }
}

#[test]
fn a_running_program_that_is_not_chrome_never_counts() {
    assert!(!ThisComputer.is_chrome(std::process::id()));
}

#[test]
fn the_folder_matches_the_one_the_server_uses() {
    let from = |os: &str, set: &[(&str, &str)]| {
        default_data_dir(os, |key| set.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string()))
    };
    assert_eq!(from("linux", &[("HOME", "/home/user")]), Some("/home/user/.config/google-chrome".into()));
    assert_eq!(from("linux", &[("HOME", "/home/user"), ("XDG_CONFIG_HOME", "/srv/config")]), Some("/srv/config/google-chrome".into()));
    assert_eq!(
        from("linux", &[("CHROME_CONFIG_HOME", ""), ("XDG_CONFIG_HOME", ""), ("HOME", "/home/user")]),
        Some("/home/user/.config/google-chrome".into())
    );
    assert_eq!(from("macos", &[("HOME", "/home/user")]), Some("/home/user/Library/Application Support/Google/Chrome".into()));
    assert_eq!(from("windows", &[("LOCALAPPDATA", "local")]), Some(Path::new("local").join("Google").join("Chrome").join("User Data")));
    assert_eq!(from("macos", &[]), None);
}

#[test]
fn server_errors_become_one_next_step_without_a_folder_name() {
    let waiting = "Tool \"list_pages\" timed out after 60000ms waiting for the browser connection to be established. The connection attempt will be retried automatically on the next tool call.";
    let missing = "Could not connect to Chrome. Check if Chrome is running and remote debugging is enabled by going to chrome://inspect/#remote-debugging.\nCause: Could not find DevToolsActivePort for chrome at /home/user/.config/google-chrome/DevToolsActivePort";
    assert_eq!(explain(waiting), Some(Problem::NotAllowed));
    assert_eq!(explain(missing), Some(Problem::NotTurnedOn));
    assert_eq!(explain("Could not connect to Chrome. Cause: refused"), Some(Problem::NotAllowed));
    assert_eq!(explain("Element uid 1_2 not found"), None);
    for problem in [Problem::NotRunning, Problem::TooOld(120), Problem::NotTurnedOn, Problem::NotAllowed] {
        assert!(!problem.message().contains("/home"));
    }
}

#[test]
fn only_known_calls_without_side_effects_count_as_reading() {
    assert!(only_reads("take_snapshot", &json!({"pageId": 1})));
    assert!(only_reads("take_snapshot", &json!({"filePath": null})));
    assert!(!only_reads("take_snapshot", &json!({"filePath": "/home/user/page.txt"})));
    assert!(only_reads("select_page", &json!({"pageId": 1, "bringToFront": false})));
    assert!(!only_reads("select_page", &json!({"pageId": 1, "bringToFront": true})));
    for tool in ["take_screenshot", "click", "fill", "navigate_page", "new_page", "upload_file", "evaluate_script", "a_later_tool"] {
        assert!(!only_reads(tool, &json!({})), "{tool}");
    }
}

#[test]
fn a_file_outside_the_temporary_folder_is_refused_with_a_next_step() {
    let home = tempfile::tempdir().unwrap();
    let (temp, private) = (home.path().join("temp"), home.path().join("private"));
    for dir in [&temp, &private] {
        std::fs::create_dir(dir).unwrap();
        write(dir, "report.txt", "demo");
    }
    let upload = |path: &Path| check_files_in(&temp, &json!({"pageId": 1, "filePaths": [temp.join("report.txt"), path]}));
    let save = |path: &Path| check_files_in(&temp, &json!({"filePath": path}));
    assert_eq!(upload(&temp.join("report.txt")), Ok(()));
    assert_eq!(save(&temp.join("new").join("page.txt")), Ok(()));
    assert_eq!(check_files_in(&temp, &json!({"pageId": 1})), Ok(()));

    let refused = upload(&private.join("report.txt")).unwrap_err();
    assert!(refused.contains("can only upload files from the temporary folder") && refused.contains("themselves"), "{refused}");
    assert!(save(&private.join("page.txt")).unwrap_err().contains("can only save files in the temporary folder"));
    for path in [temp.join("..").join("private").join("report.txt"), temp.join("no").join("..").join("..").join("page.txt"), "report.txt".into(), "".into()] {
        assert!(upload(&path).is_err() && save(&path).is_err(), "{}", path.display());
    }
    assert!(upload(&temp.join("missing.txt")).unwrap_err().starts_with("There is no file at"));

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&private, temp.join("link")).unwrap();
        assert!(upload(&temp.join("link").join("report.txt")).is_err());
    }
}

#[test]
fn the_temporary_folder_matches_the_one_the_server_uses() {
    let from = |os: &str, set: &[(&str, &str)]| {
        temp_dir(os, |key| set.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string()))
    };
    // Eva does not pass TMPDIR on, so the server never sees it.
    for os in ["macos", "linux"] {
        assert_eq!(from(os, &[("TMPDIR", "/home/user/scratch")]), Path::new("/tmp"));
    }
    assert_eq!(from("windows", &[("TEMP", "one"), ("TMP", "two")]), Path::new("one"));
    assert_eq!(from("windows", &[("TEMP", ""), ("TMP", "two")]), Path::new("two"));
    assert_eq!(from("windows", &[("SYSTEMROOT", "win")]), Path::new("win").join("temp"));
}

#[test]
fn a_plan_can_name_it_in_the_ways_eva_shows_it() {
    for name in [SERVICE, "My Chrome (signed in)", "my chrome", "My signed-in Chrome"] {
        assert!(is_named(name), "{name}");
    }
    for name in ["chrome-devtools", "Chrome DevTools", "Mail"] {
        assert!(!is_named(name), "{name}");
    }
}

fn store(dir: &Path) -> PluginStore<MemoryVault> {
    PluginStore::with_default_catalog(dir, MemoryVault::new()).unwrap()
}

#[test]
fn it_starts_off_and_no_setting_can_share_it_beyond_eva() {
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let none = BTreeMap::new();
    let account = store.save_account(SERVICE, "Mine", &none, &none, None, &[]).unwrap();
    let saved = || store.account_records().unwrap().remove(0);
    assert_eq!(saved().enabled, eva_only(false));
    assert!(store.save_unassigned_account(SERVICE, "Second", &none, &none).is_err());

    store.set_account_engines(&account.id, true, &BTreeSet::new()).unwrap();
    let shared = saved();
    assert_eq!(shared.enabled, eva_only(true));

    let refused = [
        store.set_account_engines(&account.id, true, &BTreeSet::from([Harness::Codex])).unwrap_err(),
        store.set_enabled(&account.id, Some(Harness::Freehand), None, true, false).unwrap_err(),
        store.set_enabled(&account.id, None, Some(project.path()), true, false).unwrap_err(),
        store.allow_tool(&account.id, "take_snapshot").unwrap_err(),
        store.set_allowed_tools(&account.id, &["list_pages"]).unwrap_err(),
    ];
    for error in refused {
        assert_eq!(error.message(), EVA_ONLY);
    }
    assert_eq!(saved(), shared);

    // Turning it off invalidates approvals already given in a chat.
    store.set_account_engines(&account.id, false, &BTreeSet::new()).unwrap();
    assert_eq!(saved().enabled, eva_only(false));
    assert_ne!(saved().native_revision, shared.native_revision);
}

#[test]
fn a_file_edited_by_hand_cannot_widen_access() {
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let none = BTreeMap::new();
    let account = store.save_account(SERVICE, "Mine", &none, &none, None, &[]).unwrap();
    let path = store.store_path();
    let mut raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let record = &mut raw["accounts"][&account.id];
    record["allowed_tools"] = json!(["click", "list_pages"]);
    record["enabled"] = json!({
        "harnesses": {"claude": true, "freehand": true},
        "projects": {"/home/user/demo-repo": true},
        "claude_chat_tools": ["click"],
        "omp_chat_tools": ["click"],
    });
    std::fs::write(&path, raw.to_string()).unwrap();

    let record = store.account_records().unwrap().remove(0);
    assert_eq!(record.enabled, eva_only(false));
    assert!(record.allowed_tools.is_empty());
    for harness in Harness::ALL {
        let plan = store.plan_launch(project.path(), harness, &BTreeSet::new(), true).unwrap();
        assert!(plan.servers.is_empty());
        assert!(plan.rows.iter().all(|row| row.status == RowStatus::Off));
    }
}

#[test]
fn it_attaches_with_reporting_off_and_only_an_attended_caller_can_start_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let none = BTreeMap::new();
    let account = store.save_account(SERVICE, "Mine", &none, &none, None, &[]).unwrap();
    let programs = crate::FakeProgramLookup::new(&["node", "npx"]);
    assert_eq!(store.mcp_config(&account.id, &programs).unwrap_err().message(), EVA_ONLY);

    let config = store.attended_mcp_config(&account.id, &programs).unwrap();
    assert_eq!(config.timeouts.shutdown, CLOSE_WAIT);
    let eva_mcp::TransportConfig::Stdio { args, env, .. } = config.transport else {
        panic!("a local server");
    };
    let existing = store.catalog().get("chrome-devtools").unwrap();
    assert_eq!(store.catalog().get(SERVICE).unwrap().version, existing.version);
    for flag in ["--autoConnect", "--no-usage-statistics", "--no-performance-crux", "--no-javascript-evaluation", "--no-file-navigations", "--experimental-structured-content"] {
        assert!(args.iter().any(|arg| arg == flag), "{flag}");
    }
    for flag in ["--isolated", "--headless", "--userDataDir", "--executablePath", "--browserUrl"] {
        assert!(!args.iter().any(|arg| arg.starts_with(flag)), "{flag}");
    }
    assert_eq!(env["CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS"], "1");
    assert!(env.keys().all(|key| key == "CHROME_DEVTOOLS_MCP_NO_UPDATE_CHECKS" || CONFIG_HOME.contains(&key.as_str())));
}

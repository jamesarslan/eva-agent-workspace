//! Repairs work on real files in a temporary folder. Nothing outside it is touched.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use eva_doctor::repair::group_of;
use eva_doctor::settings::hide_values;
use eva_doctor::{
    repair, run, DiskFiles, HostEnv, Outcome, RealEnv, Repair, RepairFiles, Row, SettingsCheck,
    Status, CHECKS, LAST_GOOD_SETTINGS_FILE,
};

const GOOD: &str = "owner_name = \"Alex\"\n\n[chat]\napproval_wait_secs = 40\n";

struct Data(PathBuf);

impl Data {
    fn new(name: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("eva-repair-{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create data folder");
        let data = Self(dir.canonicalize().expect("real path"));
        data.mode("", 0o700);
        data
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.path(name), bytes).expect("write file");
    }

    fn mode(&self, name: &str, mode: u32) {
        DiskFiles.set_mode(&self.path(name), mode).expect("set permissions");
    }

    fn env(&self) -> RealEnv {
        RealEnv::new().at(self.0.clone()).with_settings_reader(refuse_text_wait)
    }

    fn row(&self, id: &str) -> Row {
        row_in(&self.env(), id)
    }

    /// Names in the data folder that start with `prefix`.
    fn named(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = fs::read_dir(&self.0)
            .expect("list data folder")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.starts_with(prefix))
            .collect();
        out.sort();
        out
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Stands in for the daemon's reader: `approval_wait_secs` must be a number.
fn refuse_text_wait(path: &Path) -> SettingsCheck {
    match fs::read_to_string(path) {
        Ok(text) if text.contains("approval_wait_secs = \"") => {
            SettingsCheck::Refused(format!("Settings file {} could not be read at line 4.", path.display()))
        }
        _ => SettingsCheck::Usable,
    }
}

fn row_in(env: &dyn HostEnv, id: &str) -> Row {
    run(env, Some(&[group_of(id).expect("known check")]), false)
        .expect("run check")
        .into_iter()
        .find(|r| r.id == id)
        .expect("row")
}

fn fix(data: &Data, id: &str, dry_run: bool) -> Repair {
    repair(&data.env(), &DiskFiles, &data.row(id), dry_run)
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

#[test]
fn broken_settings_are_kept_and_the_last_good_ones_come_back() {
    let broken: [(&str, &[u8]); 4] = [
        ("syntax", b"owner_name = \"Alex\"\n[chat\napproval_wait_secs = 40\n"),
        ("wrong type", b"owner_name = \"Sam\"\n\n[chat]\napproval_wait_secs = \"three\"\n"),
        ("not text", b"owner_name = \"\xff\xfe\"\n"),
        ("emptied", b""),
    ];
    for (what, bytes) in broken {
        let data = Data::new("settings");
        data.write("eva.toml", bytes);
        data.write(LAST_GOOD_SETTINGS_FILE, GOOD);

        let row = data.row("settings-file");
        assert_eq!(row.status, Status::Fail, "{what}: {row:?}");
        assert!(row.repair.is_some(), "{what}: {row:?}");
        assert!(row.fix.contains("eva doctor settings-file --fix"), "{what}: {row:?}");

        let planned = fix(&data, "settings-file", true);
        assert_eq!(planned.outcome, Outcome::Planned, "{what}: {planned:?}");
        assert_eq!(fs::read(data.path("eva.toml")).unwrap(), bytes, "{what}: a dry run changes nothing");
        assert!(data.named("eva.toml.broken").is_empty(), "{what}");

        let done = fix(&data, "settings-file", false);
        assert_eq!(done.outcome, Outcome::Repaired, "{what}: {done:?}");
        assert_eq!(fs::read_to_string(data.path("eva.toml")).unwrap(), GOOD, "{what}");
        assert_eq!(done.after.expect("checked again").status, Status::Ok, "{what}");
        let kept = data.named("eva.toml.broken");
        assert_eq!(kept.len(), 1, "{what}: {kept:?}");
        assert_eq!(done.kept, vec![data.path(&kept[0]).display().to_string()], "{what}");
        assert_eq!(fs::read(data.path(&kept[0])).unwrap(), bytes, "{what}: the broken file is kept as it was");
        assert!(data.named("eva.toml.new").is_empty(), "{what}: no temporary file is left");
        #[cfg(unix)]
        for name in ["eva.toml", kept[0].as_str()] {
            assert_eq!(mode_of(&data.path(name)), 0o600, "{what}: {name}");
        }
    }
}

#[test]
fn a_repair_names_the_settings_that_change_but_never_their_values() {
    let data = Data::new("differences");
    data.write(
        "eva.toml",
        "owner_name = \"Alex\"\n[chat]\napproval_wait_secs = \"private-value\"\n[server]\nbind = \"192.0.2.10:9\"\n",
    );
    data.write(LAST_GOOD_SETTINGS_FILE, GOOD);
    let planned = fix(&data, "settings-file", true);
    let text = planned.changes.join(" ");
    assert!(text.contains("chat.approval_wait_secs, server"), "{text}");
    assert!(!text.contains("private-value") && !text.contains("192.0.2.10"), "{text}");
}

#[test]
fn settings_without_a_usable_copy_are_left_alone() {
    let data = Data::new("no-copy");
    data.write("eva.toml", "[server\n");
    assert_eq!(data.row("settings-file").repair, None);
    let result = fix(&data, "settings-file", false);
    assert_eq!(result.outcome, Outcome::Skipped, "{result:?}");
    assert!(result.reason.contains("no copy of settings"), "{result:?}");

    data.write(LAST_GOOD_SETTINGS_FILE, "[also broken\n");
    let result = fix(&data, "settings-file", false);
    assert_eq!(result.outcome, Outcome::Skipped, "{result:?}");
    assert!(result.reason.contains("cannot be used either"), "{result:?}");
    assert_eq!(fs::read_to_string(data.path("eva.toml")).unwrap(), "[server\n");

    // A file that can be read is never replaced, even with an unknown key in it.
    data.write("eva.toml", "owner_nam = \"Alex\"\n");
    data.write(LAST_GOOD_SETTINGS_FILE, GOOD);
    let result = fix(&data, "settings-file", false);
    assert_eq!(result.outcome, Outcome::Skipped, "{result:?}");
    assert!(result.reason.contains("does not guess"), "{result:?}");
}

#[cfg(unix)]
#[test]
fn a_locked_and_broken_settings_file_needs_a_second_yes_before_it_is_replaced() {
    // Another account's rules do not apply to the administrator, who can read every file.
    let data = Data::new("locked");
    data.write("eva.toml", GOOD);
    data.mode("eva.toml", 0o000);
    if fs::read(data.path("eva.toml")).is_ok() {
        return;
    }
    let row = data.row("settings-file");
    assert_eq!(row.status, Status::Fail, "{row:?}");
    let done = fix(&data, "settings-file", false);
    assert_eq!(done.outcome, Outcome::Repaired, "{done:?}");
    assert!(done.kept.is_empty(), "nothing was replaced: {done:?}");
    assert_eq!(mode_of(&data.path("eva.toml")), 0o600);

    data.write("eva.toml", "[server\n");
    data.write(LAST_GOOD_SETTINGS_FILE, GOOD);
    data.mode("eva.toml", 0o000);
    let row = data.row("settings-file");
    let planned = repair(&data.env(), &DiskFiles, &row, true);
    let done = repair(&data.env(), &DiskFiles, &row, false);
    assert_eq!(row.repair, Some(done.changes.join(" ")), "only what was offered: {done:?}");
    assert_eq!(planned.changes, done.changes);
    assert_eq!(done.outcome, Outcome::Repaired, "{done:?}");
    assert!(done.reason.starts_with("That part is repaired. Something else is left:"), "{done:?}");
    assert_eq!(fs::read_to_string(data.path("eva.toml")).unwrap(), "[server\n", "the file is not replaced yet");

    // The check that ran afterwards offers the second repair, and that one runs on its own.
    let next = done.after.expect("checked again");
    assert_eq!(next.status, Status::Fail, "{next:?}");
    let second = repair(&data.env(), &DiskFiles, &next, false);
    assert_eq!(next.repair, Some(second.changes.join(" ")), "{second:?}");
    assert_eq!(second.outcome, Outcome::Repaired, "{second:?}");
    assert_eq!(fs::read_to_string(data.path("eva.toml")).unwrap(), GOOD);
}

#[test]
fn a_repair_that_was_shown_does_not_turn_into_another_one() {
    let data = Data::new("shown");
    data.write("eva.toml", "[server\n");
    data.write(LAST_GOOD_SETTINGS_FILE, GOOD);
    let shown = data.row("settings-file");
    data.write("eva.toml", "[chat]\napproval_wait_secs = \"three\"\n");
    let result = repair(&data.env(), &DiskFiles, &shown, false);
    assert_eq!(result.outcome, Outcome::Skipped, "{result:?}");
    assert!(result.reason.starts_with("Nothing was changed"), "{result:?}");
    assert!(data.named("eva.toml.broken").is_empty());
}

#[cfg(unix)]
#[test]
fn a_linked_settings_file_is_not_replaced() {
    let data = Data::new("linked");
    data.write("elsewhere.toml", "[server\n");
    data.write(LAST_GOOD_SETTINGS_FILE, GOOD);
    std::os::unix::fs::symlink(data.path("elsewhere.toml"), data.path("eva.toml")).unwrap();
    let result = fix(&data, "settings-file", false);
    assert_eq!(result.outcome, Outcome::Skipped, "{result:?}");
    assert_eq!(fs::read_to_string(data.path("elsewhere.toml")).unwrap(), "[server\n");
}

#[cfg(unix)]
#[test]
fn an_open_data_folder_and_token_file_become_private_in_one_repair() {
    let data = Data::new("private");
    data.write("secrets.env", "EVA_API_BEARER_TOKEN=demo\n");
    data.mode("secrets.env", 0o644);
    data.mode("", 0o755);
    let done = fix(&data, "data-dir", false);
    assert_eq!(done.changes.len(), 2, "{done:?}");
    assert!(done.changes[0].contains("700 instead of 755"), "{done:?}");
    assert!(done.changes[1].contains("600 instead of 644"), "{done:?}");
    assert!(!format!("{done:?}").contains("demo"), "the token file is not opened: {done:?}");
    assert_eq!(mode_of(&data.0), 0o700);
    assert_eq!(mode_of(&data.path("secrets.env")), 0o600);
}

#[cfg(unix)]
#[test]
fn an_open_folder_of_chatgpt_sign_ins_becomes_private() {
    let data = Data::new("chatgpt");
    fs::create_dir_all(data.path("chatgpt")).unwrap();
    data.mode("", 0o700);
    data.mode("chatgpt", 0o755);
    let row = data.row("data-dir");
    assert!(row.status == Status::Warn && row.detail.contains("ChatGPT"), "{row:?}");
    let done = fix(&data, "data-dir", false);
    assert_eq!(done.changes.len(), 1, "{done:?}");
    assert_eq!(mode_of(&data.path("chatgpt")), 0o700);
}

#[test]
fn a_record_of_a_stopped_model_server_is_moved_aside_and_a_live_one_is_not() {
    let data = Data::new("record");
    fs::create_dir_all(data.path("run")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let record = |pid: u32, start: &str, program: &str| {
        format!(
            "{{\"pid\":{pid},\"process_start_id\":\"{start}\",\"process_program\":\"{program}\",\"port\":{port},\"model_id\":\"demo\"}}"
        )
    };
    let me = data.env().process_identity(std::process::id()).expect("own process");
    data.write("run/serve.json", record(me.pid, &me.start_id, &me.program.replace('\\', "\\\\")));
    let row = data.row("port-model");
    assert_eq!((row.status, &row.repair), (Status::Warn, &None), "{row:?}");
    assert_eq!(fix(&data, "port-model", false).outcome, Outcome::Skipped);
    assert!(data.path("run/serve.json").is_file(), "a live server keeps its record");

    data.write("run/serve.json", record(me.pid, "another start", "another program"));
    let row = data.row("port-model");
    assert!(row.repair.is_some(), "{row:?}");
    // Something that still answers on that port may be the server after all.
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    assert_eq!(repair(&data.env(), &DiskFiles, &row, false).outcome, Outcome::Skipped);
    drop(listener);

    let done = repair(&data.env(), &DiskFiles, &row, false);
    assert!(matches!(done.outcome, Outcome::Repaired), "{done:?}");
    assert!(!data.path("run/serve.json").exists());
    assert!(Path::new(&done.kept[0]).is_file(), "{done:?}");
}

#[test]
fn every_other_check_says_why_eva_leaves_it_alone() {
    let data = Data::new("reasons");
    // `hidden-browser` looks at the programs of this computer, so its tests have a list of their own.
    for id in CHECKS.iter().filter(|id| !matches!(**id, "data-dir" | "settings-file" | "ports" | "hidden-browser")) {
        let row = Row::new(*id, *id, Status::Fail, "broken", "do this");
        let result = repair(&data.env(), &DiskFiles, &row, false);
        assert_eq!(result.outcome, Outcome::Skipped, "{id}");
        assert!(result.reason.contains("Eva"), "{id}: {}", result.reason);
    }
    let row = Row::new("google-signin", "Google sign-in", Status::Warn, "expired", "sign in");
    assert_eq!(repair(&data.env(), &DiskFiles, &row, false).outcome, Outcome::Skipped);
}

/// Every change fails, and says so.
#[derive(Default)]
struct FullDisk(RefCell<Vec<&'static str>>);

impl RepairFiles for FullDisk {
    fn set_mode(&self, _: &Path, _: u32) -> Result<(), String> {
        Err("The disk is read-only.".into())
    }
    fn keep_copy(&self, _: &Path, _: &str) -> Result<PathBuf, String> {
        self.0.borrow_mut().push("keep");
        Err("The disk is full.".into())
    }
    fn move_aside(&self, _: &Path, _: &str) -> Result<PathBuf, String> {
        Err("The disk is full.".into())
    }
    fn replace(&self, _: &Path, _: &str) -> Result<(), String> {
        self.0.borrow_mut().push("replace");
        Err("The disk is full.".into())
    }
    fn end(&self, _: u32) -> Result<(), String> {
        unreachable!("no browser is part of this")
    }
}

#[test]
fn a_failed_copy_stops_the_repair_before_the_file_is_replaced() {
    let data = Data::new("full");
    data.write("eva.toml", "[server\n");
    data.write(LAST_GOOD_SETTINGS_FILE, GOOD);
    let disk = FullDisk::default();
    let result = repair(&data.env(), &disk, &data.row("settings-file"), false);
    assert_eq!(result.outcome, Outcome::Failed);
    assert_eq!(result.reason, "The disk is full.");
    assert!(result.changes.is_empty(), "{result:?}");
    assert_eq!(*disk.0.borrow(), ["keep"]);
    assert_eq!(result.after.expect("checked again").status, Status::Fail);
}

#[test]
fn messages_hide_quoted_values_and_old_rows_still_load() {
    for (reason, shown) in [
        ("invalid type: string \"a \\\"private\\\" value\", expected u32", "wrong kind of value: text, expected a whole number"),
        ("invalid type: integer `777123`, expected a string", "wrong kind of value: a whole number, expected text"),
        ("invalid type: floating point `7.5`, expected a boolean", "wrong kind of value: a number, expected true or false"),
        ("invalid type: boolean `true`, expected struct ServerConfig", "wrong kind of value: true or false, expected a section"),
        ("unknown variant `private`, expected one of `classic`, `harness`", "unknown choice, expected one of `classic`, `harness`"),
        ("unknown variant `a`, expected b`, expected `classic`", "unknown choice, expected `classic`"),
        ("unknown variant `private`, there are no variants", "unknown choice"),
        ("duplicate key `bind`", "duplicate key `bind`"),
    ] {
        assert_eq!(hide_values(reason), shown);
    }
    let row: Row = serde_json::from_str(
        r#"{"id":"git","title":"Git","status":"ok","detail":"ready","fix":""}"#,
    )
    .expect("a row saved by an older Eva");
    assert_eq!(row.repair, None);
}

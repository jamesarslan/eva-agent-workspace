#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(unix)]
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use eva_sessions::same_folder;
use eva_sessions::{
    claude_folders, find_with_env, harnesses, harnesses_from, head, list, posix_line, project_dir,
    read_session_turns, recent_with_env, resume_args, stamp, stores,
    strip_verbatim_path, strip_verbatim_prefix, windows_line, Env, Find, SessionError, SessionSummary,
    StoreKind, StoreLocation, Turn, TurnSpeaker, HEAD,
};
use ring::digest::{digest, SHA256};
use rusqlite::Connection;
use serde_json::{json, Value};

const ONE: &str = "11111111-1111-4111-8111-111111111111";
const TWO: &str = "22222222-2222-4222-8222-222222222222";
const THREE: &str = "33333333-3333-4333-8333-333333333333";
const FOUR: &str = "44444444-4444-4444-8444-444444444444";
const FIVE: &str = "55555555-5555-4555-8555-555555555555";
const SIX: &str = "66666666-6666-4666-8666-666666666666";
const SEVEN: &str = "77777777-7777-4777-8777-777777777777";

const OPENCODE_SESSION_TABLE: &str = "create table session (id text primary key, parent_id text, directory text, title text, time_created integer, time_updated integer, time_archived integer)";

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct Scratch {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    #[cfg(unix)]
    proj: PathBuf,
    other: PathBuf,
    project: String,
    encoded: String,
}

impl Scratch {
    fn new() -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let raw = std::env::temp_dir().join(format!(
            "eva-sessions-test-{}-{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&raw);
        fs::create_dir_all(&raw).unwrap();
        let root = strip_verbatim_path(fs::canonicalize(&raw).unwrap());
        let home = root.join("home");
        let data = root.join("data");
        let proj = root.join("proj");
        let other = root.join("other");
        for dir in [&home, &data, &proj, &other] {
            fs::create_dir_all(dir).unwrap();
        }
        let project = proj.to_string_lossy().into_owned();
        let encoded: String = project
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        Self {
            root,
            home,
            data,
            #[cfg(unix)]
            proj,
            other,
            project,
            encoded,
        }
    }

    fn env(&self) -> TestEnv {
        TestEnv {
            home: self.home.clone(),
            data: self.data.clone(),
            vars: HashMap::new(),
            windows: false,
        }
    }

    fn omp(&self, name: &str, rows: &[Value], profile: Option<&str>, mtime: Option<u64>) -> PathBuf {
        let home = match profile {
            Some(p) => self.home.join(".omp").join("profiles").join(p).join("agent"),
            None => self.home.join(".omp").join("agent"),
        };
        let path = home.join("sessions").join("x").join(name);
        write_jsonl(&path, rows, mtime)
    }

    fn claude(&self, ident: &str, rows: &[Value], slot: Option<&str>, mtime: Option<u64>) -> PathBuf {
        let root = match slot {
            Some(s) => self.data.join("clients").join(s).join("claude"),
            None => self.home.join(".claude"),
        };
        let path = root
            .join("projects")
            .join(&self.encoded)
            .join(format!("{ident}.jsonl"));
        write_jsonl(&path, rows, mtime)
    }

    fn rollout(&self, ident: &str, day: &str, slot: Option<&str>, suffix: &str) -> PathBuf {
        let root = match slot {
            Some(s) => self.data.join("clients").join(s).join("codex"),
            None => self.home.join(".codex"),
        };
        let name = format!("rollout-2026-11-{day}T09-00-00-{ident}{suffix}");
        let path = root.join("sessions").join("2026").join("11").join(day).join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }

    fn codex_meta(&self, ident: &str, cwd: Option<&str>, extra: Option<(&str, Value)>) -> Value {
        let mut payload = serde_json::Map::new();
        payload.insert("id".into(), json!(ident));
        payload.insert("cwd".into(), json!(cwd.unwrap_or(&self.project)));
        if let Some((k, v)) = extra {
            payload.insert(k.into(), v);
        }
        json!({
            "timestamp": "2026-11-22T09:00:00.000Z",
            "type": "session_meta",
            "payload": payload,
        })
    }

    fn database(&self, folder: Option<&Path>) -> PathBuf {
        let base = folder
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.home.join(".local/share"));
        let path = base.join("opencode/opencode.db");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(Clone)]
struct TestEnv {
    home: PathBuf,
    data: PathBuf,
    vars: HashMap<String, String>,
    windows: bool,
}

impl TestEnv {
    fn with_var(mut self, k: &str, v: impl Into<String>) -> Self {
        self.vars.insert(k.to_string(), v.into());
        self
    }

    fn with_windows(mut self, windows: bool) -> Self {
        self.windows = windows;
        self
    }
}

impl Env for TestEnv {
    fn home_dir(&self) -> Option<PathBuf> {
        Some(self.home.clone())
    }

    fn data_dir(&self) -> Option<PathBuf> {
        Some(self.data.clone())
    }

    fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }

    fn is_windows(&self) -> bool {
        self.windows
    }
}

fn write_jsonl(path: &Path, rows: &[Value], mtime: Option<u64>) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut text = String::new();
    for r in rows {
        text.push_str(&serde_json::to_string(r).unwrap());
        text.push('\n');
    }
    fs::write(path, text).unwrap();
    if let Some(secs) = mtime {
        set_mtime(path, secs);
    }
    path.to_path_buf()
}

fn set_mtime(path: &Path, secs: u64) {
    let file = File::options().write(true).open(path).unwrap();
    let ts: SystemTime = UNIX_EPOCH + Duration::from_secs(secs);
    file.set_modified(ts).unwrap();
}

fn sha256_hex(s: &str) -> String {
    let sum = digest(&SHA256, s.as_bytes());
    sum.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn zstd_compress(data: &[u8]) -> Vec<u8> {
    zstd::stream::encode_all(data, 0).unwrap()
}

fn copy_dir_all(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

// --- Translated RecentTests (14 tests) ---

#[test]
fn test_omp_headers_and_folder_filter() {
    let s = Scratch::new();
    let env = s.env();
    let mine = s.omp(
        "a.jsonl",
        &[
            json!({"type": "title", "title": "Fix login"}),
            json!({"type": "session", "cwd": s.project, "timestamp": "2026-11-20T10:00:00.000Z", "id": "omp-1"}),
        ],
        None,
        None,
    );
    s.omp(
        "b.jsonl",
        &[json!({"type": "session", "cwd": s.other.to_string_lossy(), "timestamp": "2026-11-20T10:00:00.000Z", "id": "omp-2"})],
        Some("workbench-abc"),
        None,
    );
    let bare = s.omp(
        "c.jsonl",
        &[json!({"type": "session", "cwd": s.project, "timestamp": "2026-11-20T10:00:00.000Z"})],
        Some("workbench-abc"),
        None,
    );
    s.omp("bad.jsonl", &[json!([1, 2])], Some("workbench-abc"), None);
    let deep = s.omp("deep.jsonl", &[], Some("workbench-abc"), None);
    fs::write(&deep, "[".repeat(200_000)).unwrap();
    s.omp(
        "p.jsonl",
        &[json!({"type": "session", "cwd": s.project, "timestamp": "2026-11-20T10:00:00.000Z", "id": "omp-3"})],
        Some("personal"),
        None,
    );

    let rows: HashMap<String, SessionSummary> = recent_with_env(&env, &s.project, Some("OMP"), None)
        .into_iter()
        .map(|r| (r.path.clone(), r))
        .collect();
    assert_eq!(rows.len(), 2);
    let mine_s = mine.to_string_lossy().into_owned();
    let bare_s = bare.to_string_lossy().into_owned();
    assert!(rows.contains_key(&mine_s));
    assert!(rows.contains_key(&bare_s));

    let row = &rows[&mine_s];
    assert_eq!(row.store, StoreKind::Account);
    assert_eq!(row.session, "omp-1");
    assert_eq!(row.title, "Fix login");
    assert_eq!(row.date, "2026-11-20T10:00:00.000Z");
    assert_eq!(row.harness, "OMP");
    assert_eq!(row.home, s.home.join(".omp").join("agent").to_string_lossy());
    assert_eq!(row.command, posix_line(&["omp", "--resume", &mine_s]));
    assert_eq!(row.id, sha256_hex(&mine_s));
    assert!(row.updated.ends_with(".000Z") && row.updated.len() == 24);

    let row = &rows[&bare_s];
    assert_eq!(row.store, StoreKind::Workbench);
    assert_eq!(row.session, "");
    assert_eq!(row.title, "OMP session");
    assert_eq!(row.command, "");
}

#[test]
fn test_titles_are_sanitised() {
    let s = Scratch::new();
    let env = s.env();
    let title = format!("Fix\x1b[31m login\nnow \u{202e}{}", "x".repeat(300));
    s.omp(
        "a.jsonl",
        &[
            json!({"type": "title", "title": title}),
            json!({"type": "session", "id": "omp-1", "cwd": s.project, "timestamp": "t"}),
        ],
        None,
        None,
    );
    let shown = &recent_with_env(&env, &s.project, Some("OMP"), None)[0].title;
    assert!(
        shown.starts_with("Fix [31m login now x"),
        "unexpected title: {shown:?}"
    );
    assert!(shown.chars().all(|c| !c.is_control() && c != '\u{202e}'));
    assert!(shown.chars().count() <= 130);
}

#[test]
fn test_claude_cwd_confirms_the_folder() {
    let s = Scratch::new();
    let env = s.env();
    let mine = s.claude(
        ONE,
        &[
            json!({"type": "mode", "sessionId": "x"}),
            json!({
                "type": "user",
                "isMeta": true,
                "message": {"role": "user", "content": "meta"},
                "cwd": s.project,
                "timestamp": "2026-11-21T10:00:00.000Z"
            }),
            json!({"type": "user", "message": {"role": "user", "content": "<command-name>x"}}),
            json!({"type": "user", "message": {"role": "user", "content": "Add   tests\nplease"}, "cwd": s.project}),
            json!({"type": "user", "message": {"role": "user", "content": "second question"}}),
        ],
        None,
        None,
    );
    s.claude(
        TWO,
        &[json!({"type": "user", "message": {"role": "user", "content": "Add   tests\nplease"}, "cwd": s.other.to_string_lossy()})],
        None,
        None,
    );
    s.claude(
        THREE,
        &[json!({"type": "user", "message": {"role": "user", "content": "Add   tests\nplease"}})],
        None,
        None,
    );
    s.claude(
        FOUR,
        &[
            json!({"type": "user", "message": {"role": "user", "content": "Add   tests\nplease"}, "cwd": s.project}),
            json!({"type": "custom-title", "customTitle": "Named run"}),
        ],
        Some("aaaaaaaaaaaa"),
        None,
    );

    let rows: HashMap<String, SessionSummary> =
        recent_with_env(&env, &s.project, Some("Claude Code"), None)
            .into_iter()
            .map(|r| (r.session.clone(), r))
            .collect();
    assert_eq!(rows.len(), 2);
    assert!(rows.contains_key(ONE));
    assert!(rows.contains_key(FOUR));

    let r1 = &rows[ONE];
    assert_eq!(r1.title, "Add tests please");
    assert_eq!(r1.store, StoreKind::Account);
    assert_eq!(r1.date, "2026-11-21T10:00:00.000Z");
    assert_eq!(r1.path, mine.to_string_lossy());
    assert_eq!(r1.command, posix_line(&["claude", "--resume", ONE]));

    let r4 = &rows[FOUR];
    assert_eq!(r4.title, "Named run");
    assert_eq!(r4.store, StoreKind::Workbench);
    assert_eq!(r4.command, "");
    assert_eq!(
        r4.home,
        s.data.join("clients").join("aaaaaaaaaaaa").join("claude").to_string_lossy()
    );
}

#[test]
fn test_codex_plain_zst_and_legacy() {
    let s = Scratch::new();
    let env = s.env();

    write_jsonl(
        &s.rollout(ONE, "22", Some("bbbbbbbbbbbb"), ".jsonl"),
        &[s.codex_meta(ONE, None, None)],
        None,
    );

    let cut = s.rollout(TWO, "21", None, ".jsonl.zst");
    let long_json = format!(
        "{{\"timestamp\":\"2026-11-22T09:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":{},\"cwd\":{},\"base_instructions\":{{\"text\":\"{}\"}}}}}}\n",
        serde_json::to_string(TWO).unwrap(),
        serde_json::to_string(&s.project).unwrap(),
        "x".repeat(HEAD + 100_000)
    );
    fs::write(&cut, zstd_compress(long_json.as_bytes())).unwrap();
    let split = json!({"type": "session_meta", "payload": {"pad": "p".repeat(1500), "cwd": s.project}});
    let mut late = serde_json::to_vec(&split).unwrap();
    late.push(b'\n');
    let mut frames = zstd_compress(&late[..700]);
    frames.extend_from_slice(&zstd_compress(&late[700..]));
    fs::write(s.rollout(THREE, "20", None, ".jsonl.zst"), frames).unwrap();

    write_jsonl(
        &s.rollout(FOUR, "19", None, ".jsonl"),
        &[json!({"id": "old", "timestamp": "x", "instructions": null})],
        None,
    );
    fs::write(
        s.rollout(FIVE, "18", None, ".jsonl.zst"),
        b"not a zstd frame",
    )
    .unwrap();
    write_jsonl(
        &s.rollout(SIX, "17", None, ".jsonl"),
        &[json!([{"cwd": s.project}])],
        None,
    );
    let notes = s.rollout(SEVEN, "16", None, ".jsonl").with_file_name("notes.jsonl");
    write_jsonl(&notes, &[s.codex_meta(SEVEN, None, None)], None);

    let rows: HashMap<String, SessionSummary> = recent_with_env(&env, &s.project, Some("Codex"), None)
        .into_iter()
        .map(|r| (r.session.clone(), r))
        .collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.contains_key(ONE));
    assert!(rows.contains_key(TWO));
    assert!(rows.contains_key(THREE));

    assert_eq!(rows[ONE].store, StoreKind::Workbench);
    assert_eq!(rows[ONE].title, "Codex session");
    assert_eq!(rows[ONE].date, "2026-11-22T09:00:00.000Z");
    assert_eq!(rows[ONE].command, "");

    assert_eq!(rows[TWO].store, StoreKind::Account);
    assert_eq!(rows[TWO].title, "Codex session");
    assert_eq!(rows[TWO].date, "2026-11-22T09:00:00.000Z");
    assert_eq!(rows[TWO].path, cut.to_string_lossy());
    assert_eq!(rows[TWO].command, posix_line(&["codex", "resume", TWO]));
}

#[test]
fn test_reader_stops_at_head() {
    let s = Scratch::new();
    let env = s.env();
    let first = json!({"type": "user", "message": {"role": "user", "content": "Big one"}, "cwd": s.project});
    let filler = json!({"type": "assistant", "message": {"role": "assistant", "content": "y".repeat(4000)}});
    let mut rows_in = Vec::with_capacity(521);
    rows_in.push(first);
    for _ in 0..520 {
        rows_in.push(filler.clone());
    }
    let path = s.claude(ONE, &rows_in, None, None);
    assert!(fs::metadata(&path).unwrap().len() > 2 * 1024 * 1024);

    let listed = recent_with_env(&env, &s.project, Some("Claude Code"), None);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].title, "Big one");
    assert_eq!(head(&path, HEAD).unwrap().len(), HEAD);

    let packed = s.root.join("big.jsonl.zst");
    fs::write(&packed, zstd_compress(&vec![b'z'; 4 * HEAD])).unwrap();
    assert_eq!(head(&packed, HEAD).unwrap().len(), HEAD);
    assert_eq!(head(&path, 10).unwrap().len(), 10);
}

#[test]
fn test_opencode_rows() {
    let s = Scratch::new();
    let env = s.env();
    let db = s.database(None);
    {
        let con = Connection::open(&db).unwrap();
        con.execute(OPENCODE_SESSION_TABLE, []).unwrap();
        let seed: &[(&str, Option<&str>, &str, &str, i64, i64, Option<i64>)] = &[
            ("ses_1", None, &s.project, "Open\x07 one", 1795000000000, 1795000100000, None),
            ("ses_2", Some("ses_1"), &s.project, "child", 1795000000000, 1795000200000, None),
            ("ses_3", None, s.other.to_str().unwrap(), "elsewhere", 1795000000000, 1795000300000, None),
            ("ses_4", None, &s.project, "archived", 1795000000000, 1795000400000, Some(1795000500000)),
            ("-x", None, &s.project, "option", 1795000000000, 1795000600000, None),
        ];
        for (id, parent, dir, title, created, updated, archived) in seed {
            con.execute(
                "insert into session values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![id, parent, dir, title, created, updated, archived],
            )
            .unwrap();
        }
    }

    let rows = recent_with_env(&env, &s.project, Some("opencode"), None);
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.session, "ses_1");
    assert_eq!(row.title, "Open one");
    assert_eq!(row.path, "");
    assert_eq!(row.store, StoreKind::Account);
    assert_eq!(row.date, stamp(1795000000.0));
    assert_eq!(row.updated, stamp(1795000100.0));
    assert_eq!(row.command, posix_line(&["opencode", "--session", "ses_1"]));
    assert_eq!(row.id, sha256_hex("opencode:ses_1"));

    let odd = s.root.join("x#y z%41");
    copy_dir_all(&s.home.join(".local/share"), &odd);
    let odd_env = s.env().with_var("XDG_DATA_HOME", odd.to_string_lossy());
    let odd_rows = recent_with_env(&odd_env, &s.project, Some("opencode"), None);
    assert_eq!(odd_rows.len(), 1);
    assert_eq!(odd_rows[0].session, "ses_1");

    fs::remove_file(&db).unwrap();
    {
        let con = Connection::open(&db).unwrap();
        con.execute("create table other (id text)", []).unwrap();
    }
    assert!(recent_with_env(&env, &s.project, Some("opencode"), None).is_empty());

    fs::write(&db, b"not a database at all").unwrap();
    assert!(recent_with_env(&env, &s.project, Some("opencode"), None).is_empty());
}

#[test]
fn test_recent_orders_and_limits() {
    let s = Scratch::new();
    let env = s.env();
    let old = s.omp(
        "a.jsonl",
        &[json!({"type": "session", "id": "omp-1", "cwd": s.project, "timestamp": "t"})],
        None,
        Some(1795000100),
    );
    s.claude(
        ONE,
        &[json!({"type": "user", "message": {"role": "user", "content": "Hello"}, "cwd": s.project})],
        None,
        Some(1795000300),
    );
    let rolled = write_jsonl(
        &s.rollout(TWO, "22", None, ".jsonl"),
        &[s.codex_meta(TWO, None, None)],
        Some(1795000200),
    );
    let _ = rolled;

    let rows = recent_with_env(&env, &s.project, None, None);
    let names: Vec<&str> = rows.iter().map(|r| r.harness.as_str()).collect();
    assert_eq!(names, vec!["Claude Code", "Codex", "OMP"]);
    assert_eq!(rows[2].updated, stamp(1795000100.0));
    assert_eq!(recent_with_env(&env, &s.project, None, Some(2)).len(), 2);
    assert_eq!(recent_with_env(&env, &s.project, None, Some(20)).len(), 3);
    assert_eq!(
        recent_with_env(&env, &s.project, Some("Codex"), None)
            .iter()
            .map(|r| r.harness.as_str())
            .collect::<Vec<_>>(),
        vec!["Codex"]
    );
    assert!(recent_with_env(&env, &s.project, Some("Hermes"), None).is_empty());
    for row in &rows {
        assert_eq!(row.id.len(), 64);
        assert!(row.id.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
    }
    assert_eq!(
        rows.iter().map(|r| &r.id).collect::<Vec<_>>(),
        recent_with_env(&env, &s.project, None, None)
            .iter()
            .map(|r| &r.id)
            .collect::<Vec<_>>()
    );
    assert_eq!(rows[2].id, sha256_hex(&old.to_string_lossy()));
}

#[test]
fn test_find_requires_a_row_id() {
    let s = Scratch::new();
    let env = s.env();
    s.omp(
        "a.jsonl",
        &[json!({"type": "session", "id": "omp-1", "cwd": s.project, "timestamp": "t"})],
        None,
        None,
    );
    let row = recent_with_env(&env, &s.project, None, None).remove(0);
    assert_eq!(find_with_env(&env, &s.project, &row.id), Some(row.clone()));
    for bad in [
        "../x",
        "",
        &row.id.to_uppercase(),
        &"0".repeat(64),
        &format!("{}0", row.id),
    ] {
        assert_eq!(find_with_env(&env, &s.project, bad), None);
    }
}

#[test]
fn test_session_ids_cannot_become_options() {
    let s = Scratch::new();
    let env = s.env();
    let msg = json!({"type": "user", "message": {"role": "user", "content": "Hello"}, "cwd": s.project});
    s.claude("--dangerously-skip-permissions", &[msg.clone()], None, None);
    s.claude("bad id", &[msg], None, None);
    assert!(recent_with_env(&env, &s.project, Some("Claude Code"), None).is_empty());

    let dummy = |harness: &str, session: &str, path: &str| SessionSummary {
        id: "0".repeat(64),
        harness: harness.to_string(),
        store: StoreKind::Account,
        home: String::new(),
        session: session.to_string(),
        title: String::new(),
        date: String::new(),
        updated: String::new(),
        path: path.to_string(),
        command: String::new(),
    };
    for (harness, row) in [
        ("Claude Code", dummy("Claude Code", "--continue", "")),
        ("Codex", dummy("Codex", "a b", "")),
        ("opencode", dummy("opencode", "", "")),
        ("OMP", dummy("OMP", "", "--config=/tmp/x")),
        ("Pi", dummy("Pi", "", "")),
    ] {
        let err = resume_args(harness, Some(&row)).unwrap_err();
        assert!(
            err.to_string().contains("no longer available"),
            "{harness}: {err}"
        );
    }
}

#[test]
fn test_dates_are_sanitised() {
    let s = Scratch::new();
    let env = s.env();
    let odd = format!("2026-11-20\x1b]0;x\x07T10:00\n{}", "9".repeat(5000));
    s.omp(
        "a.jsonl",
        &[json!({"type": "session", "id": "omp-1", "cwd": s.project, "timestamp": odd})],
        None,
        None,
    );
    s.claude(
        ONE,
        &[json!({"type": "user", "message": {"role": "user", "content": "Hello"}, "cwd": s.project, "timestamp": odd})],
        None,
        None,
    );
    let mut m2 = s.codex_meta(TWO, None, None);
    m2.as_object_mut().unwrap().insert("timestamp".into(), json!(odd));
    write_jsonl(&s.rollout(TWO, "22", None, ".jsonl"), &[m2], None);

    let long_odd = format!(
        "{{\"timestamp\":{},\"type\":\"session_meta\",\"payload\":{{\"id\":{},\"cwd\":{},\"base_instructions\":{{\"text\":\"{}\"}}}}}}\n",
        serde_json::to_string(&odd).unwrap(),
        serde_json::to_string(THREE).unwrap(),
        serde_json::to_string(&s.project).unwrap(),
        "x".repeat(HEAD + 1000)
    );
    fs::write(s.rollout(THREE, "21", None, ".jsonl"), long_odd).unwrap();
    let rows = recent_with_env(&env, &s.project, None, None);
    let mut harnesses_found: Vec<&str> = rows.iter().map(|r| r.harness.as_str()).collect();
    harnesses_found.sort();
    assert_eq!(harnesses_found, vec!["Claude Code", "Codex", "Codex", "OMP"]);
    for row in &rows {
        assert!(
            row.date.starts_with("2026-11-20 ]0;x T10:00 9"),
            "unexpected date: {:?}",
            row.date
        );
        assert!(row.date.chars().all(|c| !c.is_control()));
        assert!(row.date.chars().count() <= 40);
    }
}

#[test]
fn test_claude_folder_name_ignores_case() {
    let s = Scratch::new();
    let asked = json!({"type": "user", "message": {"role": "user", "content": "Hello"}, "cwd": s.project});
    let mine = s.claude(ONE, &[asked], None, None);
    let root = s.home.join(".claude/projects");
    let swapped: String = s
        .project
        .chars()
        .map(|c| {
            if c.is_lowercase() {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c.to_lowercase().next().unwrap_or(c)
            }
        })
        .collect();
    assert_eq!(claude_folders(&root, &swapped), vec![mine]);
    assert!(claude_folders(&root, &format!("{}x", s.project)).is_empty());
}

#[test]
fn test_windows_command_is_safe_to_paste() {
    assert_eq!(
        windows_line(&["claude", "--resume", ONE]),
        format!("claude --resume {ONE}")
    );
    assert_eq!(
        windows_line(&["opencode", "--session", "ses_1:a.b"]),
        "opencode --session ses_1:a.b"
    );
    assert_eq!(
        windows_line(&["omp", "--resume", r"C:\Users\me\.omp\a_b-1.jsonl"]),
        r"omp --resume C:\Users\me\.omp\a_b-1.jsonl"
    );
    for path in [
        r"C:\Users\a&calc\x.jsonl",
        r"C:\Users\Ann Lee\x.jsonl",
        "C:\\Users\\J\u{00f6}rg\\x|y<z>(1);'2'.jsonl",
    ] {
        assert_eq!(
            windows_line(&["omp", "--resume", path]),
            format!("omp --resume \"{path}\"")
        );
    }
    for path in [
        r"C:\a\%PATH%\x.jsonl",
        r"C:\a\$(calc)\x.jsonl",
        r"C:\a\`calc`\x.jsonl",
        r#"C:\a\"x.jsonl"#,
        "C:\\a\\\u{201c}x.jsonl",
        r"C:\a\!x!.jsonl",
        r"C:\a\x^.jsonl",
        "C:\\a\\x\ny.jsonl",
        r"C:\a b\",
    ] {
        assert_eq!(windows_line(&["omp", "--resume", path]), "", "path={path}");
    }

    let s = Scratch::new();
    let header = json!({"type": "session", "id": "omp-1", "cwd": s.project, "timestamp": "t"});
    let plain = s.omp("a.jsonl", &[header.clone()], None, None);
    let quoted = write_jsonl(
        &s.home.join(".omp").join("agent").join("sessions").join("a&calc b").join("b.jsonl"),
        &[header.clone()],
        None,
    );
    let refused = write_jsonl(
        &s.home.join(".omp").join("agent").join("sessions").join("%PATH%").join("c.jsonl"),
        &[header],
        None,
    );
    let win_env = s.env().with_windows(true);
    let rows: HashMap<String, String> = recent_with_env(&win_env, &s.project, Some("OMP"), None)
        .into_iter()
        .map(|r| (r.path, r.command))
        .collect();
    assert_eq!(
        rows[&plain.to_string_lossy().into_owned()],
        format!("omp --resume {}", plain.to_string_lossy())
    );
    assert_eq!(
        rows[&quoted.to_string_lossy().into_owned()],
        format!("omp --resume \"{}\"", quoted.to_string_lossy())
    );
    assert_eq!(rows[&refused.to_string_lossy().into_owned()], "");
}

#[cfg(unix)]
#[test]
fn test_readers_skip_fifos_and_links_out_of_the_store() {
    use std::os::unix::fs::symlink;
    use std::process::Command;

    let s = Scratch::new();
    let env = s.env();
    let combined = json!({
        "type": "session",
        "id": "omp-1",
        "cwd": s.project,
        "timestamp": "t",
        "message": {"role": "user", "content": "Hello"}
    });
    let outside = write_jsonl(&s.root.join("outside.jsonl"), &[combined], None);

    let header = json!({"type": "session", "id": "omp-1", "cwd": s.project, "timestamp": "t"});
    let asked = json!({"type": "user", "message": {"role": "user", "content": "Hello"}, "cwd": s.project});

    let kept = s.omp("a.jsonl", &[header], None, None);
    assert!(Command::new("mkfifo")
        .arg(kept.with_file_name("fifo.jsonl"))
        .status()
        .unwrap()
        .success());
    symlink(&outside, kept.with_file_name("link.jsonl")).unwrap();
    symlink(&s.root, kept.parent().unwrap().parent().unwrap().join("away")).unwrap();

    let named = s.claude(ONE, &[asked], None, None);
    assert!(Command::new("mkfifo")
        .arg(named.with_file_name(format!("{TWO}.jsonl")))
        .status()
        .unwrap()
        .success());
    symlink(&outside, named.with_file_name(format!("{THREE}.jsonl"))).unwrap();

    let rolled = write_jsonl(
        &s.rollout(FOUR, "22", None, ".jsonl"),
        &[s.codex_meta(FOUR, None, None)],
        None,
    );
    assert!(Command::new("mkfifo")
        .arg(s.rollout(FIVE, "22", None, ".jsonl"))
        .status()
        .unwrap()
        .success());
    let outside_meta = write_jsonl(
        &s.root.join("meta.jsonl"),
        &[s.codex_meta(SIX, None, None)],
        None,
    );
    symlink(&outside_meta, s.rollout(SIX, "22", None, ".jsonl")).unwrap();

    let project = s.project.clone();
    let handle = thread::spawn(move || recent_with_env(&env, &project, None, None));
    let found = handle.join().expect("reader thread panicked");
    let mut paths: Vec<String> = found.into_iter().map(|r| r.path).collect();
    paths.sort();
    let mut expected = vec![
        kept.to_string_lossy().into_owned(),
        named.to_string_lossy().into_owned(),
        rolled.to_string_lossy().into_owned(),
    ];
    expected.sort();
    assert_eq!(paths, expected);
}

#[test]
fn test_account_home_ignores_a_relocated_home() {
    let s = Scratch::new();
    let slot = s.data.join("clients/s/claude");
    let env_relocated = s
        .env()
        .with_var("CLAUDE_CONFIG_DIR", slot.to_string_lossy());
    assert_eq!(
        stores(&env_relocated, "Claude Code")[0].home,
        s.home.join(".claude")
    );

    let env_custom = s
        .env()
        .with_var("CLAUDE_CONFIG_DIR", s.other.to_string_lossy());
    assert_eq!(
        stores(&env_custom, "Claude Code")[0],
        StoreLocation {
            home: s.other.clone(),
            root: s.other.join("projects"),
            store: StoreKind::Account,
        }
    );

    fs::create_dir_all(&slot).unwrap();
    let env = s.env();
    assert_eq!(
        stores(&env, "Codex"),
        vec![
            StoreLocation {
                home: s.home.join(".codex"),
                root: s.home.join(".codex/sessions"),
                store: StoreKind::Account,
            },
            StoreLocation {
                home: slot.parent().unwrap().join("codex"),
                root: slot.parent().unwrap().join("codex/sessions"),
                store: StoreKind::Workbench,
            },
        ]
    );
    assert_eq!(
        stores(&env, "Pi")[1].root,
        slot.parent().unwrap().join("pi/sessions")
    );
    fs::create_dir_all(s.home.join(".hermes/profiles/work")).unwrap();
    let hermes: Vec<_> = stores(&env, "Hermes").into_iter().map(|place| place.root).collect();
    assert_eq!(
        hermes,
        [s.home.join(".hermes/state.db"), s.home.join(".hermes/profiles/work/state.db")]
    );
    let moved = s.env().with_var("HERMES_HOME", s.other.to_string_lossy());
    assert_eq!(stores(&moved, "Hermes")[0].root, s.other.join("state.db"));
    assert!(stores(&env, "Aider").is_empty());
}

// --- Translated FolderTests (5 tests) ---

#[test]
fn test_project_dir() {
    let s = Scratch::new();
    for raw in ["", "   ", "relative", "docs/x"] {
        let err = project_dir(raw).unwrap_err();
        assert!(
            err.to_string().contains("Choose a project folder first."),
            "raw={raw:?}: {err}"
        );
    }
    let missing = s.root.join("missing");
    let err = project_dir(&missing.to_string_lossy()).unwrap_err();
    assert!(err
        .to_string()
        .contains("no longer exists; choose another folder"));

    let note = s.root.join("note.txt");
    fs::write(&note, "x").unwrap();
    let err = project_dir(&note.to_string_lossy()).unwrap_err();
    assert!(err
        .to_string()
        .contains("Choose a project folder, not a file."));

    assert_eq!(project_dir(&s.project).unwrap(), s.project);
    let with_sep = format!("{}{}", s.project, std::path::MAIN_SEPARATOR);
    assert_eq!(project_dir(&with_sep).unwrap(), s.project);
}

#[cfg(unix)]
#[test]
fn test_project_dir_keeps_a_folder_whose_name_ends_in_a_space() {
    let s = Scratch::new();
    let spaced = s.root.join("proj ");
    fs::create_dir(&spaced).unwrap();
    assert_eq!(
        project_dir(&spaced.to_string_lossy()).unwrap(),
        spaced.to_string_lossy()
    );
    assert_eq!(project_dir(&s.project).unwrap(), s.project);
}

#[cfg(unix)]
#[test]
fn test_project_dir_resolves_a_symlinked_folder() {
    use std::os::unix::fs::symlink;

    let s = Scratch::new();
    let link = s.root.join("link");
    symlink(&s.proj, &link).unwrap();
    assert_eq!(project_dir(&link.to_string_lossy()).unwrap(), s.project);
}

#[cfg(target_os = "macos")]
#[test]
fn test_project_dir_returns_the_stored_case() {
    let s = Scratch::new();
    let mixed = s.root.join("MixedCase");
    fs::create_dir(&mixed).unwrap();
    if !s.root.join("mixedcase").is_dir() {
        return;
    }
    assert_eq!(
        project_dir(&s.root.join("mixedcase").to_string_lossy()).unwrap(),
        mixed.to_string_lossy()
    );
    assert!(same_folder(
        &s.root.join("MIXEDCASE").to_string_lossy(),
        &mixed.to_string_lossy()
    ));
}

#[cfg(unix)]
#[test]
fn test_same_folder_resolves_symlinks() {
    use std::os::unix::fs::symlink;

    let s = Scratch::new();
    let link = s.root.join("link");
    symlink(&s.proj, &link).unwrap();
    assert!(same_folder(&link.to_string_lossy(), &s.project));
    assert!(same_folder(&s.project, &s.project));
    assert!(!same_folder(&s.other.to_string_lossy(), &s.project));
    for odd in ["", "proj", &s.root.join("missing").to_string_lossy(), "/x\0y"] {
        assert!(!same_folder(odd, &s.project));
    }
}

// --- Translated harness & resume_args tests ---

#[test]
fn test_harnesses_are_the_readable_ones() {
    assert_eq!(
        harnesses(),
        vec!["OMP", "Pi", "Claude Code", "Codex", "opencode", "Hermes"]
    );
    let known = ["OMP", "Pi", "Claude Code", "Codex", "Aider", "opencode"];
    assert_eq!(
        harnesses_from(&known),
        vec!["OMP", "Pi", "Claude Code", "Codex", "opencode"]
    );
    let without_oc = ["OMP", "Pi", "Claude Code", "Codex", "Aider"];
    assert_eq!(
        harnesses_from(&without_oc),
        vec!["OMP", "Pi", "Claude Code", "Codex"]
    );
}

#[test]
fn test_resume_args_table() {
    for (harness, expected) in [
        ("OMP", vec!["--resume"]),
        ("Pi", vec!["--resume"]),
        ("Claude Code", vec!["--resume"]),
        ("Codex", vec!["resume"]),
        ("opencode", vec!["--continue"]),
        ("Hermes", vec!["--continue"]),
    ] {
        assert_eq!(resume_args(harness, None).unwrap(), expected);
    }

    let make_row = |harness: &str| SessionSummary {
        id: "0".repeat(64),
        harness: harness.to_string(),
        store: StoreKind::Account,
        home: String::new(),
        session: ONE.to_string(),
        title: String::new(),
        date: String::new(),
        updated: String::new(),
        path: "/h/s.jsonl".to_string(),
        command: String::new(),
    };

    for (harness, expected) in [
        ("OMP", vec!["--resume", "/h/s.jsonl"]),
        ("Pi", vec!["--session", "/h/s.jsonl"]),
        ("Claude Code", vec!["--resume", ONE]),
        ("Codex", vec!["resume", ONE]),
        ("opencode", vec!["--session", ONE]),
        ("Hermes", vec!["--resume", ONE]),
    ] {
        assert_eq!(
            resume_args(harness, Some(&make_row(harness))).unwrap(),
            expected
        );
    }

    let profile = SessionSummary { home: "/h/.hermes/profiles/work".into(), ..make_row("Hermes") };
    assert_eq!(resume_args("Hermes", Some(&profile)).unwrap(), ["-p", "work", "--resume", ONE]);

    let err = resume_args("Aider", None).unwrap_err();
    assert!(err
        .to_string()
        .contains("Aider sessions cannot be resumed from Workbench"));
}

// --- New security & full-session turn tests ---

#[cfg(unix)]
#[test]
fn test_never_reads_credentials_or_follows_out_of_root_paths() {
    use std::os::unix::fs::symlink;

    let s = Scratch::new();
    let env = s.env();

    // Place fake credential/settings files alongside history folders.
    let claude_creds = s.home.join(".claude/.credentials.json");
    fs::create_dir_all(claude_creds.parent().unwrap()).unwrap();
    fs::write(&claude_creds, r#"{"token":"fake-test-secret"}"#).unwrap();

    let codex_auth = s.home.join(".codex/auth.json");
    fs::create_dir_all(codex_auth.parent().unwrap()).unwrap();
    fs::write(&codex_auth, r#"{"access_token":"fake-test-secret"}"#).unwrap();

    let omp_settings = s.home.join(".omp/agent/settings.json");
    fs::create_dir_all(omp_settings.parent().unwrap()).unwrap();
    fs::write(&omp_settings, r#"{"apiKey":"fake-test-secret"}"#).unwrap();

    // Symlink from inside history roots to credential files outside the history folders.
    let omp_sessions = s.home.join(".omp/agent/sessions/x");
    fs::create_dir_all(&omp_sessions).unwrap();
    symlink(&omp_settings, omp_sessions.join("leak.jsonl")).unwrap();

    let claude_proj = s.home.join(".claude/projects").join(&s.encoded);
    fs::create_dir_all(&claude_proj).unwrap();
    symlink(&claude_creds, claude_proj.join(format!("{ONE}.jsonl"))).unwrap();

    let codex_day = s.home.join(".codex/sessions/2026/11/22");
    fs::create_dir_all(&codex_day).unwrap();
    symlink(
        &codex_auth,
        codex_day.join(format!("rollout-2026-11-22T09-00-00-{TWO}.jsonl")),
    )
    .unwrap();

    // Listing must skip all of them.
    assert!(recent_with_env(&env, &s.project, None, None).is_empty());

    // Direct full-session read with a path escaping allowed_root must fail with OutsideRoot.
    let escape_summary = SessionSummary {
        id: "0".repeat(64),
        harness: "OMP".to_string(),
        store: StoreKind::Account,
        home: s.home.join(".omp/agent").to_string_lossy().into_owned(),
        session: "omp-1".to_string(),
        title: "Leak".to_string(),
        date: String::new(),
        updated: String::new(),
        path: omp_sessions.join("leak.jsonl").to_string_lossy().into_owned(),
        command: String::new(),
    };
    let err = read_session_turns(&escape_summary, &s.home.join(".omp/agent/sessions")).unwrap_err();
    assert!(matches!(err, SessionError::OutsideRoot(_)), "got {err:?}");

    // Direct path to credential file outside root must also fail with OutsideRoot.
    let direct_cred_summary = SessionSummary {
        path: claude_creds.to_string_lossy().into_owned(),
        harness: "Claude Code".to_string(),
        ..escape_summary
    };
    let err =
        read_session_turns(&direct_cred_summary, &s.home.join(".claude/projects")).unwrap_err();
    assert!(matches!(err, SessionError::OutsideRoot(_)), "got {err:?}");
}

#[test]
fn test_full_turns_omp_and_pi() {
    let s = Scratch::new();
    let env = s.env();
    s.omp(
        "full.jsonl",
        &[
            json!({"type": "title", "title": "Fix bug"}),
            json!({"type": "session", "id": "omp-9", "cwd": s.project, "timestamp": "2026-11-20T10:00:00.000Z"}),
            json!({
                "type": "message",
                "timestamp": "2026-11-20T10:00:01.000Z",
                "message": {"role": "user", "content": "Check main.rs"}
            }),
            json!({
                "type": "message",
                "timestamp": "2026-11-20T10:00:02.000Z",
                "message": {
                    "role": "assistant",
                    "content": [
                        {"type": "thinking", "thinking": "internal thoughts"},
                        {"type": "text", "text": "Reading the file."},
                        {"type": "toolCall", "name": "read_file", "arguments": {"path": "src/main.rs", "huge": "payload"}}
                    ]
                }
            }),
            json!({
                "type": "message",
                "timestamp": "2026-11-20T10:00:03.000Z",
                "message": {"role": "toolResult", "content": "1000 lines of file output"}
            }),
            json!({
                "type": "message",
                "timestamp": "2026-11-20T10:00:04.000Z",
                "message": {"role": "assistant", "content": [{"type": "text", "text": "Done."}]}
            }),
        ],
        None,
        None,
    );

    let listed = recent_with_env(&env, &s.project, Some("OMP"), None);
    assert_eq!(listed.len(), 1);
    let turns = read_session_turns(&listed[0], &s.home.join(".omp/agent/sessions")).unwrap();
    assert_eq!(
        turns,
        vec![
            Turn {
                speaker: TurnSpeaker::User,
                text: "Check main.rs".to_string(),
                timestamp: "2026-11-20T10:00:01.000Z".to_string(),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "Reading the file.\n[tool: read_file]".to_string(),
                timestamp: "2026-11-20T10:00:02.000Z".to_string(),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "Done.".to_string(),
                timestamp: "2026-11-20T10:00:04.000Z".to_string(),
            },
        ]
    );
    // Verify serde round-trip on returned types.
    let encoded = serde_json::to_string(&turns).unwrap();
    let decoded: Vec<Turn> = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, turns);
}

#[test]
fn test_full_turns_claude() {
    let s = Scratch::new();
    let env = s.env();
    s.claude(
        ONE,
        &[
            json!({
                "type": "user",
                "isMeta": true,
                "cwd": s.project,
                "timestamp": "2026-11-21T10:00:00.000Z",
                "message": {"role": "user", "content": "meta prompt"}
            }),
            json!({
                "type": "user",
                "cwd": s.project,
                "timestamp": "2026-11-21T10:00:01.000Z",
                "message": {"role": "user", "content": "Run tests"}
            }),
            json!({
                "type": "assistant",
                "timestamp": "2026-11-21T10:00:02.000Z",
                "message": {
                    "role": "assistant",
                    "content": [
                        {"type": "text", "text": "Running cargo test."},
                        {"type": "tool_use", "name": "bash", "input": {"command": "cargo test"}}
                    ]
                }
            }),
            json!({
                "type": "user",
                "timestamp": "2026-11-21T10:00:03.000Z",
                "message": {
                    "role": "user",
                    "content": [{"type": "tool_result", "content": "long test output"}]
                }
            }),
            json!({
                "type": "assistant",
                "timestamp": "2026-11-21T10:00:04.000Z",
                "message": {"role": "assistant", "content": "All green."}
            }),
        ],
        None,
        None,
    );

    let listed = recent_with_env(&env, &s.project, Some("Claude Code"), None);
    let turns = read_session_turns(&listed[0], &s.home.join(".claude/projects")).unwrap();
    assert_eq!(
        turns,
        vec![
            Turn {
                speaker: TurnSpeaker::User,
                text: "Run tests".to_string(),
                timestamp: "2026-11-21T10:00:01.000Z".to_string(),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "Running cargo test.\n[tool: bash]".to_string(),
                timestamp: "2026-11-21T10:00:02.000Z".to_string(),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "All green.".to_string(),
                timestamp: "2026-11-21T10:00:04.000Z".to_string(),
            },
        ]
    );
}

#[test]
fn test_full_turns_codex_plain_and_zst() {
    let s = Scratch::new();
    let env = s.env();
    // What Codex itself writes in between is nobody's turn.
    let from_codex = |role: &str, text: &str| json!({
        "timestamp": "2026-11-22T09:00:00.000Z",
        "type": "response_item",
        "payload": {"type": "message", "role": role, "content": [{"type": "input_text", "text": text}]}
    });
    let records = vec![
        s.codex_meta(ONE, None, None),
        from_codex("developer", "You are Codex."),
        from_codex("user", "<environment_context>\n  <cwd>/demo-repo</cwd>\n</environment_context>"),
        from_codex("user", "# AGENTS.md instructions for /demo-repo"),
        json!({
            "timestamp": "2026-11-22T09:00:01.000Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{"type": "input_text", "text": "Patch parser"}]
            }
        }),
        json!({
            "timestamp": "2026-11-22T09:00:02.000Z",
            "type": "response_item",
            "payload": {
                "type": "function_call",
                "name": "apply_patch",
                "arguments": "{\"patch\":\"...\"}"
            }
        }),
        json!({
            "timestamp": "2026-11-22T09:00:03.000Z",
            "type": "response_item",
            "payload": {
                "type": "function_call_output",
                "output": "very long diff output"
            }
        }),
        json!({
            "timestamp": "2026-11-22T09:00:04.000Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "Patched."}]
            }
        }),
    ];

    let mut raw = Vec::new();
    for r in &records {
        raw.extend_from_slice(&serde_json::to_vec(r).unwrap());
        raw.push(b'\n');
    }
    let zst_path = s.rollout(ONE, "22", None, ".jsonl.zst");
    fs::write(&zst_path, zstd_compress(&raw)).unwrap();

    let listed = recent_with_env(&env, &s.project, Some("Codex"), None);
    assert_eq!(listed.len(), 1);
    let turns = read_session_turns(&listed[0], &s.home.join(".codex/sessions")).unwrap();
    assert_eq!(
        turns,
        vec![
            Turn {
                speaker: TurnSpeaker::User,
                text: "Patch parser".to_string(),
                timestamp: "2026-11-22T09:00:01.000Z".to_string(),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "[tool: apply_patch]".to_string(),
                timestamp: "2026-11-22T09:00:02.000Z".to_string(),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "Patched.".to_string(),
                timestamp: "2026-11-22T09:00:04.000Z".to_string(),
            },
        ]
    );
}

#[test]
fn test_full_turns_opencode() {
    let s = Scratch::new();
    let env = s.env();
    let db = s.database(None);
    {
        let con = Connection::open(&db).unwrap();
        con.execute(OPENCODE_SESSION_TABLE, []).unwrap();
        con.execute(
            "create table message (id text primary key, session_id text, time_created integer, data text)",
            [],
        )
        .unwrap();
        con.execute(
            "create table part (id text primary key, message_id text, session_id text, time_created integer, data text)",
            [],
        )
        .unwrap();
        con.execute(
            "insert into session values ('ses_oc1', null, ?1, 'Refactor', 1795000000000, 1795000100000, null)",
            [&s.project],
        )
        .unwrap();
        con.execute(
            "insert into message values ('m1', 'ses_oc1', 1795000001000, ?1)",
            [r#"{"role":"user"}"#],
        )
        .unwrap();
        con.execute(
            "insert into part values ('p1', 'm1', 'ses_oc1', 1795000001000, ?1)",
            [r#"{"type":"text","text":"Clean up imports"}"#],
        )
        .unwrap();
        con.execute(
            "insert into message values ('m2', 'ses_oc1', 1795000002000, ?1)",
            [r#"{"role":"assistant"}"#],
        )
        .unwrap();
        con.execute(
            "insert into part values ('p2', 'm2', 'ses_oc1', 1795000002000, ?1)",
            [r#"{"type":"tool","tool":"edit_file","state":{"output":"full file"}}"#],
        )
        .unwrap();
        con.execute(
            "insert into part values ('p3', 'm2', 'ses_oc1', 1795000003000, ?1)",
            [r#"{"type":"text","text":"Imports cleaned."}"#],
        )
        .unwrap();
    }

    let listed = recent_with_env(&env, &s.project, Some("opencode"), None);
    assert_eq!(listed.len(), 1);
    let turns = read_session_turns(&listed[0], &s.home.join(".local/share/opencode")).unwrap();
    assert_eq!(
        turns,
        vec![
            Turn {
                speaker: TurnSpeaker::User,
                text: "Clean up imports".to_string(),
                timestamp: stamp(1795000001.0),
            },
            Turn {
                speaker: TurnSpeaker::Assistant,
                text: "[tool: edit_file]\nImports cleaned.".to_string(),
                timestamp: stamp(1795000002.0),
            },
        ]
    );
}

#[test]
fn test_full_turns_unsupported_harness() {
    let s = Scratch::new();
    let summary = SessionSummary {
        id: "0".repeat(64),
        harness: "Aider".to_string(),
        store: StoreKind::Account,
        home: String::new(),
        session: "h1".to_string(),
        title: String::new(),
        date: String::new(),
        updated: String::new(),
        path: String::new(),
        command: String::new(),
    };
    let err = read_session_turns(&summary, &s.root).unwrap_err();
    assert!(matches!(err, SessionError::UnsupportedHarness(_)));
}

#[test]
fn test_strip_verbatim_prefix_and_path() {
    assert_eq!(
        strip_verbatim_prefix(r"\\?\C:\Users\user\demo-repo"),
        r"C:\Users\user\demo-repo"
    );
    assert_eq!(
        strip_verbatim_prefix(r"\\?\UNC\fileserver\share\demo-repo"),
        r"\\fileserver\share\demo-repo"
    );
    assert_eq!(
        strip_verbatim_prefix("/home/user/demo-repo"),
        "/home/user/demo-repo"
    );
    assert_eq!(
        strip_verbatim_prefix(r"C:\Users\user\demo-repo"),
        r"C:\Users\user\demo-repo"
    );
    assert_eq!(
        strip_verbatim_path(PathBuf::from(r"\\?\C:\Users\user\demo-repo")),
        PathBuf::from(r"C:\Users\user\demo-repo")
    );
    assert_eq!(
        strip_verbatim_path(PathBuf::from(r"\\?\UNC\fileserver\share\demo-repo")),
        PathBuf::from(r"\\fileserver\share\demo-repo")
    );
    assert_eq!(
        strip_verbatim_path(PathBuf::from("/home/user/demo-repo")),
        PathBuf::from("/home/user/demo-repo")
    );
}

#[test]
fn test_windows_resume_strips_verbatim_prefix() {
    let row = SessionSummary {
        id: "0".repeat(64),
        harness: "OMP".to_string(),
        store: StoreKind::Account,
        home: r"C:\Users\user".to_string(),
        session: "omp-1".to_string(),
        title: "Demo".to_string(),
        date: String::new(),
        updated: String::new(),
        path: r"\\?\C:\Users\user\.omp\agent\sessions\a.jsonl".to_string(),
        command: String::new(),
    };
    let args = resume_args("OMP", Some(&row)).unwrap();
    assert_eq!(
        args,
        vec!["--resume", r"C:\Users\user\.omp\agent\sessions\a.jsonl"]
    );
    let mut cmd = vec!["omp".to_string()];
    cmd.extend(args);
    assert_eq!(
        windows_line(&cmd),
        r"omp --resume C:\Users\user\.omp\agent\sessions\a.jsonl"
    );
}

#[test]
fn the_list_goes_on_page_by_page_without_gaps_or_doubles() {
    let s = Scratch::new();
    let env = s.env();
    let said = |text: &str| json!({"type": "user", "message": {"role": "user", "content": text}, "cwd": s.project});
    for (id, text, at) in [(ONE, "Fix the build", 10), (TWO, "Write the notes", 20), (THREE, "Fix the tests", 20), (FOUR, "fix the page", 30)] {
        s.claude(id, &[said(text)], None, Some(1_795_000_000 + at));
    }
    let find = |words: Option<&str>, before: Option<String>| Find {
        folder: Some(s.project.clone()), project: None, words: words.map(Into::into), harness: Some("Claude Code".into()), before, limit: 2,
    };
    let first = list(&env, &find(None, None));
    let second = list(&env, &find(None, first.next.clone()));
    assert_eq!((first.sessions.len(), second.sessions.len(), second.next), (2, 2, None));
    let mut seen: Vec<_> = first.sessions.iter().chain(&second.sessions).map(|found| found.session.session.as_str()).collect();
    assert_eq!((seen[0], seen[3]), (FOUR, ONE));
    seen.sort_unstable();
    assert_eq!(seen, [ONE, TWO, THREE, FOUR]);
    assert!(first.sessions.iter().all(|found| found.folder == s.project && !found.running));

    let fixes = list(&env, &find(Some(" FIX "), None));
    assert_eq!((fixes.sessions.len(), fixes.next.is_some()), (2, true));
    assert_eq!(list(&env, &find(Some("fix"), fixes.next)).sessions.len(), 1);
    assert!(list(&env, &find(None, Some("gone".into()))).sessions.is_empty(), "what no page gave starts no page");
    let named = |project: &str| list(&env, &Find { project: Some(project.into()), ..find(None, None) }).sessions.len();
    let name = std::path::Path::new(&s.project).file_name().unwrap().to_str().unwrap();
    assert_eq!((named(name), named("another-repo")), (2, 0));
    assert_eq!(list(&env, &Find { limit: 5, ..Find::default() }).sessions.len(), 4, "no folder means every folder");
}

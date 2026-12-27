//! All sessions of a computer: every folder, words, pages, reading, and which ones are still open.
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use eva_sessions::{carry_over, list, named, one, read, running, stores, strip_verbatim_path, CarryOverOptions, CarryOverSource, Env, Find, Found, Program};
use rusqlite::{params, Connection};
use serde_json::{json, Value};

const START: u64 = 1_795_000_000;

/// A made-up home. It is reached through a link, as some real ones are.
struct Home {
    root: PathBuf,
    programs: Vec<Program>,
}

impl Env for Home {
    fn home_dir(&self) -> Option<PathBuf> {
        Some(self.root.join(if cfg!(unix) { "link" } else { "home" }))
    }
    fn data_dir(&self) -> Option<PathBuf> {
        Some(self.root.join("data"))
    }
    fn var(&self, _: &str) -> Option<String> {
        None
    }
    fn is_windows(&self) -> bool {
        false
    }
    fn programs(&self) -> Vec<Program> {
        self.programs.clone()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Home {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("eva-every-folder-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(root.join("home")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("home"), root.join("link")).unwrap();
        Self { root, programs: Vec::new() }
    }

    fn folder(&self, name: &str) -> String {
        let folder = self.root.join("work").join(name);
        fs::create_dir_all(&folder).unwrap();
        folder.to_str().unwrap().into()
    }

    fn write(&self, path: &str, at: u64, rows: &[Value]) -> PathBuf {
        let path = self.root.join("home").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: Vec<String> = rows.iter().map(Value::to_string).collect();
        fs::write(&path, lines.join("\n") + "\n").unwrap();
        touch(&path, at);
        path
    }

    fn omp(&self, id: &str, at: u64, folder: &str, title: &str, said: &[&str]) -> PathBuf {
        let mut rows = vec![json!({"type": "title", "title": title}), json!({"type": "session", "id": id, "cwd": folder, "timestamp": "2026-12-01"})];
        rows.extend(said.iter().enumerate().map(|(at, text)| {
            let role = if at % 2 == 0 { "user" } else { "assistant" };
            json!({"type": "message", "message": {"role": role, "content": [{"type": "text", "text": text}]}})
        }));
        self.write(&format!(".omp/agent/sessions/-work/{id}.jsonl"), at, &rows)
    }

    fn claude(&self, number: u32, at: u64, folder: &str, rows: &[Value]) -> PathBuf {
        let name: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        self.write(&format!(".claude/projects/{name}/{}.jsonl", uuid(number)), at, rows)
    }

    fn codex(&self, number: u32, at: u64, folder: &str, rows: &[Value]) -> PathBuf {
        let mut all = vec![json!({"type": "session_meta", "payload": {"id": uuid(number), "cwd": folder}})];
        all.extend_from_slice(rows);
        self.write(&format!(".codex/sessions/2026/12/01/rollout-2026-12-01T09-00-00-{}.jsonl", uuid(number)), at, &all)
    }

    fn hermes(&self, place: &str) -> Connection {
        let path = self.root.join("home").join(place);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let con = Connection::open(path).unwrap();
        con.execute_batch(
            "CREATE TABLE sessions (id TEXT PRIMARY KEY, source TEXT NOT NULL, parent_session_id TEXT, started_at REAL NOT NULL,
                ended_at REAL, end_reason TEXT, cwd TEXT, title TEXT, last_activity_at REAL, archived INTEGER NOT NULL DEFAULT 0,
                hidden INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE messages (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, role TEXT NOT NULL, content TEXT,
                tool_calls TEXT, timestamp REAL NOT NULL, _compressed_summary INTEGER NOT NULL DEFAULT 0,
                active INTEGER NOT NULL DEFAULT 1, compacted INTEGER NOT NULL DEFAULT 0);",
        )
        .unwrap();
        con
    }

    fn all(&self, find: Find) -> Vec<Found> {
        list(self, &Find { limit: 1000, ..find }).sessions
    }

    fn titles(&self, find: Find) -> Vec<String> {
        self.all(find).into_iter().map(|found| found.session.title).collect()
    }

    fn id_of(&self, title: &str) -> String {
        self.all(Find::default()).into_iter().find(|found| found.session.title == title).unwrap().session.id
    }
}

fn touch(path: &Path, at: u64) {
    File::options().append(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(START + at)).unwrap();
}

fn uuid(number: u32) -> String {
    format!("{number:08x}-1111-4111-8111-111111111111")
}

fn asked(folder: &str, text: &str) -> Value {
    json!({"type": "user", "cwd": folder, "timestamp": "2026-12-01T09:00:00Z", "message": {"role": "user", "content": text}})
}

fn typed(text: &str) -> Value {
    json!({"type": "event_msg", "payload": {"type": "user_message", "message": text}})
}

fn words(text: &str) -> Find {
    Find { words: Some(text.into()), ..Find::default() }
}

fn harness(name: &str) -> Find {
    Find { harness: Some(name.into()), ..Find::default() }
}

fn message(con: &Connection, session: &str, role: &str, content: &str, at: u32) {
    let sql = "INSERT INTO messages (session_id, role, content, timestamp) VALUES (?1, ?2, ?3, ?4)";
    con.execute(sql, params![session, role, content, START as f64 + f64::from(at)]).unwrap();
}

#[test]
fn every_program_shows_its_sessions_of_one_folder_and_of_all() {
    let home = Home::new();
    let (here, there) = (home.folder("demo-repo"), home.folder("another"));
    let gone = home.root.join("work/gone").to_str().unwrap().to_owned();
    for (at, folder) in [(10, &here), (20, &there), (30, &gone)] {
        let name = |program: &str| format!("{program} {at}");
        home.omp(&format!("omp-{at}"), at, folder, &name("OMP"), &[]);
        home.write(
            &format!(".pi/agent/sessions/-work/pi-{at}.jsonl"), at + 1,
            &[json!({"type": "session", "id": format!("pi-{at}"), "cwd": folder}),
              json!({"type": "message", "message": {"role": "user", "content": name("Pi")}})],
        );
        home.claude(at as u32, at + 2, folder, &[asked(folder, &name("Claude Code"))]);
        home.codex(at as u32, at + 3, folder, &[typed(&name("Codex"))]);
    }
    let con = home.hermes(".hermes/state.db");
    let folder = home.root.join("home/.local/share/opencode");
    fs::create_dir_all(&folder).unwrap();
    let open = Connection::open(folder.join("opencode.db")).unwrap();
    open.execute_batch(
        "CREATE TABLE session (id TEXT, parent_id TEXT, directory TEXT, title TEXT, time_created INTEGER, time_updated INTEGER, time_archived INTEGER);
         CREATE TABLE message (id TEXT, session_id TEXT, time_created INTEGER, data TEXT);
         CREATE TABLE part (id TEXT, message_id TEXT, session_id TEXT, time_created INTEGER, data TEXT);",
    )
    .unwrap();
    for (at, folder) in [(10, &here), (20, &there), (30, &gone)] {
        let millis = (START + at + 4) * 1000;
        open.execute("INSERT INTO session VALUES (?1, NULL, ?2, ?3, ?4, ?4, NULL)", params![format!("ses_{at}"), folder, format!("opencode {at}"), millis])
            .unwrap();
        open.execute("INSERT INTO message VALUES (?1, ?1, 1, '{\"role\":\"user\"}')", [format!("ses_{at}")]).unwrap();
        open.execute("INSERT INTO part VALUES (?1, ?1, ?1, 1, ?2)", [format!("ses_{at}"), format!("{{\"type\":\"text\",\"text\":\"pelican-{at}\"}}")]).unwrap();
        con.execute(
            "INSERT INTO sessions (id, source, started_at, cwd, title) VALUES (?1, 'cli', ?2, ?3, ?4)",
            params![format!("h{at}"), (START + at + 5) as f64, folder, format!("Hermes {at}")],
        )
        .unwrap();
    }

    let programs = ["Hermes", "opencode", "Codex", "Claude Code", "Pi", "OMP"];
    let expected = |at: u32| programs.iter().map(|name| format!("{name} {at}")).collect::<Vec<_>>();
    assert_eq!(home.titles(Find::default()), [expected(30), expected(20), expected(10)].concat(), "the newest first, also when the folder is gone");
    let only = |folder: &str| Find { folder: Some(folder.into()), ..Find::default() };
    assert_eq!(home.titles(only(&here)), expected(10));
    assert_eq!(home.titles(only(&gone)), expected(30));
    assert_eq!(home.titles(Find { project: Some("another".into()), ..Find::default() }), expected(20));
    for name in programs {
        assert_eq!(home.titles(harness(name)), [30, 20, 10].map(|at| format!("{name} {at}")));
        assert_eq!(home.titles(Find { harness: Some(name.into()), ..only(&there) }), [format!("{name} 20")]);
    }
    // One word: a number alone can be part of the name of the temporary folder.
    assert_eq!(home.titles(words("pelican-20")), ["opencode 20"], "the first message of a named session counts");

    let of = |title: &str| home.all(Find::default()).into_iter().find(|found| found.session.title == title).unwrap();
    assert!(["OMP 10", "Claude Code 20", "Codex 10"].iter().all(|title| of(title).can_continue()));
    assert!(["OMP 30", "Pi 10", "opencode 10", "Hermes 10"].iter().all(|title| !of(title).can_continue()));
    assert_eq!((of("Hermes 10").project(), of("Hermes 10").session.command.as_str()), ("demo-repo", "hermes --resume h10"));
}

#[test]
fn pages_reach_every_session_even_while_one_is_written() {
    let home = Home::new();
    let folder = home.folder("demo-repo");
    // More than Eva opens to find words, several of them in the same second.
    for number in 0..430_u32 {
        home.omp(&format!("s{number:03}"), u64::from(number / 4), &folder, &format!("Session {number:03}"), &["Where are the pears?"]);
    }
    let (mut seen, mut before, mut pages) = (Vec::new(), None, 0);
    loop {
        let page = list(&home, &Find { before: before.clone(), limit: 50, ..Find::default() });
        pages += 1;
        assert_eq!(page.sessions.len(), if page.next.is_some() { 50 } else { 30 });
        seen.extend(page.sessions.into_iter().map(|found| found.session.title));
        if pages == 2 {
            // The last one of this page goes on now and moves to the top.
            let last = seen.last().unwrap().strip_prefix("Session ").unwrap().to_owned();
            touch(&home.root.join(format!("home/.omp/agent/sessions/-work/s{last}.jsonl")), 9000);
        }
        before = page.next;
        if before.is_none() {
            break;
        }
        assert!(before.as_ref().unwrap().len() <= 80, "another Eva takes no longer one");
    }
    assert_eq!((pages, seen.len()), (9, 430));
    assert_eq!(seen.iter().collect::<BTreeSet<_>>().len(), 430, "none twice and none left out");

    let found = list(&home, &Find { limit: 300, ..words("pears") });
    let rest = list(&home, &Find { before: found.next, limit: 300, ..words("pears") });
    assert_eq!((found.sessions.len(), rest.sessions.len(), rest.next), (300, 100, None), "words look at the newest 400");
    for wrong in ["", "gone", "12", "x-y", "99999999999999999999-ab"] {
        assert_eq!(list(&home, &Find { before: Some(wrong.into()), limit: 5, ..Find::default() }), Default::default());
    }
}

#[test]
fn words_are_looked_for_in_title_folder_and_first_message() {
    let home = Home::new();
    let (shop, notes) = (home.folder("Shop"), home.folder("notes"));
    home.omp("a", 3, &shop, "Fix the Basket", &["The sum is wrong", "Fixed the rounding", "Now the basket icon"]);
    home.omp("b", 2, &notes, "", &["Write about the basket\nand the pears"]);
    home.omp("c", 1, &notes, "Other", &["hello"]);
    assert_eq!(home.titles(words(" BASKET ")), ["Fix the Basket", "Write about the basket and the pears"]);
    assert_eq!(home.titles(words("basket pears")), ["Write about the basket and the pears"], "each word has to be there");
    assert_eq!(home.titles(words("shop sum")), ["Fix the Basket"]);
    assert!(home.titles(words("rounding")).is_empty(), "later messages are not looked at");
    assert_eq!(home.titles(words("  ")).len(), 3);
    assert_eq!(home.titles(Find { project: Some("notes".into()), ..words("basket") }).len(), 1);
}

#[test]
fn a_session_without_a_name_is_called_after_what_the_person_said() {
    let home = Home::new();
    let folder = home.folder("demo-repo");
    let item = |text: &str| json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}});
    let context = [item("# AGENTS.md instructions for demo-repo"), item("<environment_context>\n</environment_context>")];
    let with = |rows: &[Value]| [&context[..], rows].concat();
    home.codex(1, 9, &folder, &with(&[item("Item"), typed("Count the pears")]));
    home.codex(2, 8, &folder, &with(&[item("Only an item")]));
    home.codex(3, 7, &folder, &with(&[typed("# Files mentioned:\n\n## My request for Codex:\nMove the button")]));
    home.codex(4, 6, &folder, &with(&[typed(&format!("\u{1b}[31m{}\u{202e}", "long ".repeat(9000)))]));
    home.codex(5, 5, &folder, &context);
    let helper = json!({"type": "session_meta", "payload": {"id": uuid(6), "cwd": folder, "source": {"subagent": "review"}}});
    home.write(&format!(".codex/sessions/2026/12/01/rollout-2026-12-01T09-00-00-{}.jsonl", uuid(6)), 4, &[helper, typed("Helper")]);
    let titles = home.titles(Find::default());
    assert_eq!((titles.len(), &titles[..3]), (5, &["Count the pears".to_owned(), "Only an item".into(), "Move the button".into()][..]));
    assert!(titles[3].contains("long long") && titles[3].chars().count() <= 131 && !titles[3].contains(['\u{1b}', '\u{202e}']), "{:?}", titles[3]);
    assert_eq!(titles[4], "Codex session");

    let side = |text: &str| json!({"type": "user", "isSidechain": true, "cwd": folder, "message": {"role": "user", "content": text}});
    let parts = json!({"type": "user", "cwd": folder, "message": {"role": "user", "content": [{"type": "image"}, {"type": "text", "text": "What is in this picture?"}]}});
    home.claude(1, 20, &folder, &[json!({"type": "summary"}), parts, side("Look for it")]);
    home.claude(2, 19, &folder, &[side("Helper")]);
    assert_eq!(home.titles(harness("Claude Code")), ["What is in this picture?"]);

    // The name stands in a line of its own, in the header, or nowhere.
    home.omp("own-line", 30, &folder, "Named", &["Said"]);
    home.omp("nowhere", 28, &folder, " ", &["Only said"]);
    let header = json!({"type": "session", "id": "header", "cwd": folder, "title": "In the header"});
    home.write(".omp/agent/sessions/-work/header.jsonl", 29, &[header, json!({"type": "message", "message": {"role": "user", "content": "Said"}})]);
    assert_eq!(home.titles(harness("OMP")), ["Named", "In the header", "Only said"]);
}

#[test]
fn hermes_shows_only_what_a_person_started_here() {
    let home = Home::new();
    let folder = home.folder("demo-repo");
    let con = home.hermes(".hermes/state.db");
    let add = |id: &str, source: &str, parent: Option<&str>, reason: Option<&str>, title: Option<&str>, at: u32| {
        let sql = "INSERT INTO sessions (id, source, parent_session_id, started_at, end_reason, cwd, title, last_activity_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
        con.execute(sql, params![id, source, parent, START as f64, reason, folder, title, START as f64 + f64::from(at)]).unwrap();
    };
    add("long", "cli", None, Some("compression"), Some("Pears"), 10);
    add("long2", "cli", Some("long"), None, Some("Pears #2"), 90);
    add("helper", "cli", Some("long"), None, Some("Helper of an older version"), 5);
    con.execute("UPDATE sessions SET parent_session_id = 'desk' WHERE id = 'helper'", []).unwrap();
    add("desk", "desktop", None, None, None, 80);
    add("chat", "telegram", None, None, Some("From a messenger"), 95);
    add("cron", "cron", None, None, Some("From a schedule"), 96);
    for (id, column) in [("old", "archived"), ("away", "hidden")] {
        add(id, "tui", None, None, Some(column), 97);
        con.execute(&format!("UPDATE sessions SET {column} = 1 WHERE id = ?1"), [id]).unwrap();
    }
    message(&con, "long", "user", "How many pears?", 1);
    message(&con, "long", "assistant", "Three.", 2);
    message(&con, "long", "user", "And apples?", 3);
    message(&con, "long2", "user", "A summary of before", 4);
    con.execute("UPDATE messages SET _compressed_summary = 1 WHERE content LIKE 'A summary%'", []).unwrap();
    message(&con, "long2", "user", "And apples?", 3);
    message(&con, "long2", "assistant", "Let me look.", 5);
    con.execute("UPDATE messages SET tool_calls = '[{\"function\":{\"name\":\"read_file\"}}]' WHERE content = 'Let me look.'", []).unwrap();
    message(&con, "long2", "tool", "12 apples", 6);
    message(&con, "long2", "user", "Taken back", 7);
    con.execute("UPDATE messages SET active = 0 WHERE content = 'Taken back'", []).unwrap();
    message(&con, "long2", "assistant", "Twelve.", 8);
    message(&con, "desk", "user", "\0json:[{\"type\":\"image_url\"},{\"type\":\"text\",\"text\":\"What is this?\"}]", 1);

    let work = home.hermes(".hermes/profiles/work/state.db");
    work.execute("INSERT INTO sessions (id, source, started_at, cwd, title) VALUES ('p1', 'cli', ?1, NULL, 'In a profile')", [START as f64]).unwrap();
    let old = home.root.join("home/.hermes/profiles/old/state.db");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let old = Connection::open(old).unwrap();
    old.execute_batch(
        "CREATE TABLE sessions (id TEXT, source TEXT, parent_session_id TEXT, started_at REAL, ended_at REAL, end_reason TEXT);
         CREATE TABLE messages (id INTEGER PRIMARY KEY, session_id TEXT, role TEXT, content TEXT, tool_calls TEXT, timestamp REAL);
         INSERT INTO sessions VALUES ('v1', 'cli', NULL, 1700000000, NULL, NULL);
         INSERT INTO messages VALUES (1, 'v1', 'user', 'From an early version', NULL, 1700000000);",
    )
    .unwrap();

    assert_eq!(home.titles(harness("Hermes")), ["Pears #2", "What is this?", "In a profile", "From an early version"]);
    assert_eq!(home.titles(words("how many")), ["Pears #2"], "its first message was in an older row");
    let of = |title: &str| read(&home, &home.id_of(title), None, 50).unwrap().turns;
    let said: Vec<_> = of("Pears #2").iter().map(|turn| format!("{}: {}", turn.speaker.as_str(), turn.text)).collect();
    assert_eq!(said[..3], ["user: How many pears?", "assistant: Three.", "user: And apples?"]);
    assert_eq!(said[3], "system: A summary of before");
    assert_eq!((said[4].as_str(), said.last().unwrap().as_str()), ("assistant: Let me look.\n[tool: read_file]", "assistant: Twelve."));
    assert_eq!(said.iter().filter(|text| text.contains("apples?")).count(), 1, "what goes along after a summary is said once");
    assert!(!said.iter().any(|text| text.contains("Taken back")));
    assert_eq!(of("From an early version").len(), 1);
    let profile = home.all(words("profile")).remove(0);
    assert_eq!((profile.folder.as_str(), profile.session.command.as_str()), ("", "hermes -p work --resume p1"));
}

#[test]
fn reading_starts_with_the_newest_turns_of_a_long_session() {
    let home = Home::new();
    let folder = home.folder("demo-repo");
    // Longer than what a list reads to count turns.
    let much = "pear ".repeat(1_000_000);
    home.omp("long", 1, &folder, "Long", &["First", &much, "Second", &much, "Third", &much, "Fourth", &much, "Last question", "Last answer"]);
    let id = home.id_of("Long");
    let texts = |before, limit| {
        let part = read(&home, &id, before, limit).unwrap();
        (part.first, part.turns.into_iter().map(|turn| turn.text.chars().take(13).collect::<String>()).collect::<Vec<_>>())
    };
    assert_eq!(texts(None, 2), (8, vec!["Last question".into(), "Last answer".into()]));
    assert_eq!(texts(Some(3), 2), (1, vec!["pear pear pea".into(), "Second".into()]));
    assert_eq!(texts(Some(1), 5), (0, vec!["First".into()]));
    assert_eq!(texts(Some(0), 5), (0, vec![]));
    assert!(read(&home, &"0".repeat(64), None, 5).is_err());
    assert!(read(&home, "../../etc/passwd", None, 5).is_err());

    let found = one(&home, &id).unwrap();
    let options = CarryOverOptions { workspace: folder, model: String::new() };
    let source = CarryOverSource::Tool { summary: &found.session, allowed_root: &stores(&home, "OMP")[0].root };
    let carried = carry_over(source, &home.root.join("eva"), &options).unwrap();
    assert!(fs::read_to_string(carried.path).unwrap().contains("Last answer"), "the end of a long session comes along");
}

#[test]
fn a_session_that_its_program_has_open_is_known() {
    let mut home = Home::new();
    let folder = home.folder("demo-repo");
    let open = home.omp("open", 9, &folder, "Open", &[]);
    home.omp("closed", 10, &folder, "Closed", &[]);
    home.claude(1, 8, &folder, &[asked(&folder, "Claude open")]);
    home.claude(2, 11, &folder, &[asked(&folder, "Claude closed")]);
    home.codex(1, 7, &folder, &[typed("Codex older")]);
    home.codex(2, 6, &folder, &[typed("Codex oldest")]);
    home.codex(3, 12, &home.folder("another"), &[typed("Codex elsewhere")]);
    for (number, at) in [(1, 5), (2, 4), (3, 3)] {
        let rows = [json!({"type": "session", "id": format!("pi{number}"), "cwd": folder}), json!({"type": "message", "message": {"role": "user", "content": format!("Pi {number}")}})];
        home.write(&format!(".pi/agent/sessions/-work/pi{number}.jsonl"), at, &rows);
    }
    let con = home.hermes(".hermes/state.db");
    for id in ["h1", "h2"] {
        con.execute("INSERT INTO sessions (id, source, started_at, title) VALUES (?1, 'cli', 1, ?1)", [id]).unwrap();
    }
    let list = json!({"entries": [{"session_id": "h1", "pid": 31}, {"session_id": "h2", "pid": 99}, {"pid": 31}, 5]});
    home.write(".hermes/runtime/active_sessions.json", 0, &[list]);
    home.write(".claude/sessions/21.json", 0, &[json!({"pid": 21, "sessionId": uuid(1), "cwd": folder})]);
    home.write(".claude/sessions/98.json", 0, &[json!({"pid": 98, "sessionId": uuid(2), "cwd": folder})]);
    home.write(".claude/sessions/22.key", 0, &[json!({"pid": 21, "sessionId": uuid(2)})]);
    assert!(running(&home).is_empty(), "no program runs, whatever the lists say");

    let program = |pid, name: &str, files: Vec<PathBuf>| Program { pid, name: name.into(), folder: Some(folder.clone().into()), files };
    let real = strip_verbatim_path(fs::canonicalize(open).unwrap());
    home.programs = vec![
        program(11, "omp", vec![real, "/somewhere/else.jsonl".into()]),
        program(21, "claude", vec![]),
        program(31, "python3", vec![]),
        program(41, "codex", vec![]),
        program(51, "pi", vec![]),
        program(52, "pi", vec![]),
        program(61, "zsh", vec![]),
    ];
    let found = home.all(Find::default());
    let mut marked: Vec<_> = found.iter().filter(|found| found.running).map(|found| found.session.title.as_str()).collect();
    marked.sort_unstable();
    assert_eq!(marked, ["Claude open", "Codex older", "Open", "Pi 1", "Pi 2", "h1"]);
    assert_eq!(running(&home).len(), marked.len());
    for one in &found {
        assert_eq!(one.running, one.session.command.is_empty(), "nobody is told to open it a second time");
        assert!(!(one.running && one.can_continue()));
    }
    assert!(one(&home, &home.id_of("Open")).unwrap().running);
    assert!(one(&home, &home.id_of("Closed")).unwrap().can_continue());

    // The system did not say in time what these two have open: in doubt it is the newest session.
    home.programs = ["omp", "codex"].map(|name| Program { pid: 71, name: name.into(), ..Program::default() }).into();
    let marked: Vec<_> = home.all(Find::default()).into_iter().filter(|found| found.running).map(|found| found.session.title).collect();
    assert_eq!(marked, ["Codex elsewhere", "Closed"]);

    // It did not even say which programs run: whatever Claude Code and Hermes list may be open.
    home.programs = vec![Program { name: "claude".into(), ..Program::default() }];
    let mut marked: Vec<_> = home.all(Find::default()).into_iter().filter(|found| found.running).map(|found| found.session.title).collect();
    marked.sort_unstable();
    assert_eq!(marked, ["Claude closed", "Claude open", "h1", "h2"]);
}

#[test]
fn a_session_is_found_by_the_start_of_its_id_or_by_its_own() {
    let home = Home::new();
    let folder = home.folder("demo-repo");
    home.omp("omp-one", 1, &folder, "One", &[]);
    home.codex(7, 2, &folder, &[typed("Two")]);
    let titles = |name: &str| named(&home, name).into_iter().map(|found| found.session.title).collect::<Vec<_>>();
    assert_eq!(titles(&home.id_of("One")[..12]), ["One"]);
    assert_eq!(titles("omp-one"), ["One"]);
    assert_eq!(titles(&uuid(7)), ["Two"]);
    assert!(titles("omp").is_empty() && titles("").is_empty() && titles("../x").is_empty());
}

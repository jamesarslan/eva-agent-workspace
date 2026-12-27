//! A routine starts because a page or a folder changed.
use super::*;
use watch::{Eyes, File, Files};

#[derive(Default)]
struct Seen {
    page: Mutex<Option<Result<String, String>>>,
    files: Mutex<Files>,
    text: Mutex<Option<String>>,
    looks: std::sync::atomic::AtomicUsize,
}

impl Eyes for Seen {
    fn page(&self, _: &str) -> Result<String, String> {
        self.looks.fetch_add(1, Ordering::SeqCst);
        self.page.lock().unwrap().clone().unwrap()
    }
    fn folder(&self, _: &std::path::Path) -> Result<Files, String> {
        self.looks.fetch_add(1, Ordering::SeqCst);
        Ok(self.files.lock().unwrap().clone())
    }
    fn text(&self, _: &std::path::Path, _: usize) -> Option<String> {
        self.text.lock().unwrap().clone()
    }
}

struct Home {
    dir: std::path::PathBuf,
    db: EvaDb,
    cfg: Arc<EvaConfig>,
    clock: FakeClock,
    seen: Arc<Seen>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Home {
    fn new() -> Self {
        let (dir, db) = temp_db();
        let mut cfg: EvaConfig = toml::from_str("[routines]\nretry_after_secs=0\n").unwrap();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        Self { dir, db, cfg: Arc::new(cfg), clock: FakeClock::fixed(Utc::now(), 0, "UTC"), seen: Arc::default() }
    }
    fn routine(&self, kind: ScheduleKind, on: &str) -> String {
        let schedule = RoutineSchedule { kind, time: None, hours: None, when: None, on: Some(on.into()) };
        let mut v = validate_input(&self.db, &RoutineInput::of("Watcher", "Tell me about it.", "eva", &schedule), None).ok().unwrap();
        can_start(&self.db, None, &mut v.schedule, &self.clock).unwrap();
        create_routine(&self.db, v, &self.clock).unwrap().id
    }
    fn page(&self, text: &str) {
        *self.seen.page.lock().unwrap() = Some(Ok(text.into()));
    }
    fn file(&self, name: &str, size: u64) {
        self.seen.files.lock().unwrap().insert(name.into(), File { size, changed: 1, lines: Vec::new() });
    }
    /// One pass, some seconds after the last one. Returns the words that started runs.
    fn pass(&self, after_secs: i64) -> Vec<Option<String>> {
        self.clock.set_utc(self.clock.now_utc() + ChronoDuration::seconds(after_secs));
        let eyes: Arc<dyn Eyes> = self.seen.clone();
        let pass = watch::tick(&self.cfg, &self.db, &self.clock, None, &eyes);
        pass.looks.into_iter().for_each(|l| l.join().unwrap());
        let runs: Vec<_> = pass.runs.into_iter().map(|rx| rx.recv_timeout(Duration::from_secs(20)).unwrap()).collect();
        for run in &runs {
            while is_running(&run.routine_id) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        runs.into_iter().map(|r| r.trigger.unwrap().name).collect()
    }
    fn view(&self, id: &str) -> CustomRoutineView {
        build_view(&self.db, &get_record(&self.db, id).unwrap().unwrap(), &self.clock)
    }
}

const HOUR: i64 = 3600;

#[test]
fn a_page_starts_a_routine_only_when_it_says_something_new() {
    let home = Home::new();
    home.page("# Tenders\nRoad works\nUpdated 1 minute ago");
    let id = home.routine(ScheduleKind::PageChanges, "example.com/tenders#top");
    assert_eq!(home.view(&id).schedule.on.as_deref(), Some("https://example.com/tenders"));
    assert_eq!(home.view(&id).schedule.hours, Some(3));
    // The first look only remembers, and Eva does not look again before its time.
    assert!(home.pass(1).is_empty() && home.pass(60).is_empty());
    assert_eq!(home.seen.looks.load(Ordering::SeqCst), 1);
    home.page("# Tenders\nRoad works\nUpdated 9 minutes ago");
    assert!(home.pass(3 * HOUR).is_empty() && home.pass(1).is_empty());
    assert!(home.view(&id).seen.unwrap().changed_at.is_none());

    // A page that fails or asks for a person is no change, and nothing is forgotten.
    for bad in [Err("The site did not answer.".to_string()), Ok("Checking your browser".into()), Ok(String::new())] {
        *home.seen.page.lock().unwrap() = Some(bad);
        assert!(home.pass(3 * HOUR).is_empty() && home.pass(1).is_empty());
        assert!(!home.view(&id).seen.unwrap().problem.is_empty());
    }
    home.page("# Tenders\nRoad works\nTwo lighthouses in the north");
    assert!(home.pass(3 * HOUR).is_empty());
    assert_eq!(home.pass(1), [Some("Two lighthouses in the north".to_string())]);
    let seen = home.view(&id).seen.unwrap();
    assert_eq!((seen.text.as_str(), seen.problem.as_str()), ("Two lighthouses in the north", ""));
    assert!(seen.changed_at.is_some());
    assert!(home.pass(3 * HOUR).is_empty() && home.pass(1).is_empty(), "the same page starts it once");
}

#[test]
fn a_change_waits_while_the_routine_cannot_start() {
    let home = Home::new();
    home.page("Road works");
    let id = home.routine(ScheduleKind::PageChanges, "https://example.com/tenders");
    home.pass(1);
    steps::need(&home.db, "eva", "", "sign_in", &["mail.example.com".into()]).unwrap();
    home.db.open_conn().unwrap().execute("UPDATE custom_routines SET sites_json='[\"mail.example.com\"]' WHERE id=?1", [&id]).unwrap();
    home.page("Road works\nA lighthouse");
    assert!(home.pass(3 * HOUR).is_empty() && home.pass(1).is_empty() && home.pass(1).is_empty());
    home.db.open_conn().unwrap().execute("UPDATE custom_routines SET sites_json='[]' WHERE id=?1", [&id]).unwrap();
    assert_eq!(home.pass(1), [Some("A lighthouse".to_string())]);
}

#[test]
fn a_new_file_starts_a_routine_once_it_is_complete() {
    let home = Home::new();
    let work = tempfile::tempdir().unwrap();
    let folder = work.path().join("inbox");
    std::fs::create_dir_all(&folder).unwrap();
    assert!(watch::folder(&home.db, &folder.to_string_lossy()).is_err(), "only project folders");
    let real = std::fs::canonicalize(&folder).unwrap();
    crate::projects::add_project(&home.db, &real, None).unwrap();
    home.file("old.pdf", 5);
    let id = home.routine(ScheduleKind::NewFiles, &folder.to_string_lossy());
    assert!(home.pass(1).is_empty() && home.pass(30).is_empty());
    // A film that is still being copied.
    home.file("film.mp4", 10);
    assert!(home.pass(30).is_empty());
    home.file("film.mp4", 900);
    assert!(home.pass(30).is_empty() && home.pass(1).is_empty());
    assert!(home.pass(30).is_empty());
    assert_eq!(home.pass(1), [Some("film.mp4".to_string())]);
    assert_eq!(home.view(&id).seen.unwrap().text, "film.mp4");
    assert!(home.pass(30).is_empty() && home.pass(30).is_empty(), "one start for one file");

    // What arrives while it is off does not start it afterwards.
    assert!(switch(&home.db, &id, false, "test").unwrap());
    home.file("invoice.pdf", 7);
    assert!(home.pass(30).is_empty());
    assert!(switch(&home.db, &id, true, "test").unwrap());
    assert!(home.pass(30).is_empty() && home.pass(30).is_empty() && home.pass(30).is_empty());

    // A project that was removed is no longer looked into.
    let project = crate::projects::list_projects(&home.db).unwrap().remove(0);
    crate::projects::remove_project(&home.db, &project.id).unwrap();
    home.pass(30);
    assert!(home.view(&id).seen.unwrap().problem.contains("project folders"));
}

#[test]
fn a_deleted_file_starts_a_routine_but_not_what_its_own_run_cleared_away() {
    let home = Home::new();
    let work = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(work.path()).unwrap();
    crate::projects::add_project(&home.db, &real, None).unwrap();
    for name in ["plan.pdf", "old.pdf", "film.mp4"] {
        home.file(name, 5);
    }
    let gone = |name: &str| drop(home.seen.files.lock().unwrap().remove(name));
    let id = home.routine(ScheduleKind::NewFiles, &real.to_string_lossy());
    assert!(home.pass(1).is_empty());
    // A program that saves a file may take it away for a moment.
    gone("plan.pdf");
    assert!(home.pass(30).is_empty());
    home.file("plan.pdf", 5);
    assert!(home.pass(30).is_empty() && home.pass(30).is_empty());

    gone("old.pdf");
    assert!(home.pass(30).is_empty() && home.pass(30).is_empty());
    let found: String = home.db.open_conn().unwrap().query_row("SELECT found FROM routine_watches", [], |r| r.get(0)).unwrap();
    assert!(found.starts_with("- old.pdf (deleted)\n"), "{found}");
    // While the run of it goes on, it moves another file away.
    gone("film.mp4");
    assert_eq!(home.pass(1), [Some("old.pdf (deleted)".to_string())]);
    assert!(home.pass(30).is_empty() && home.pass(30).is_empty() && home.pass(30).is_empty());
    assert_eq!(home.view(&id).seen.unwrap().text, "old.pdf (deleted)");
}

#[test]
fn of_a_changed_text_file_only_the_new_lines_are_told() {
    let home = Home::new();
    let work = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(work.path()).unwrap();
    crate::projects::add_project(&home.db, &real, None).unwrap();
    let text = |text: &str| *home.seen.text.lock().unwrap() = Some(text.into());
    let id = home.routine(ScheduleKind::NewFiles, &real.to_string_lossy());
    let row = |column: &str| -> String {
        home.db.open_conn().unwrap().query_row(&format!("SELECT {column} FROM routine_watches"), [], |r| r.get(0)).unwrap()
    };
    // The change is found in the second look, and the next pass starts the run.
    let change = |size: u64| {
        home.file("visits.txt", size);
        home.pass(30);
        home.pass(30);
        row("found")
    };
    text("Harbour 4\nQuay 5");
    home.file("visits.txt", 17);
    assert!(home.pass(1).is_empty());
    assert!(!row("known").contains("Harbour"), "Eva keeps a mark of each line and not the text");
    text("Harbour 4\nQuay 6\n\nLighthouse 7");
    let found = change(30);
    assert!(found.contains("New and changed lines of visits.txt:\nQuay 6\nLighthouse 7\n") && !found.contains("Harbour"), "{found}");
    home.pass(1);
    text("Lighthouse 7");
    assert!(change(12).contains("none. Lines were only removed or moved."), "{}", row("found"));
    home.pass(1);

    // A renewed key is left out too, although the lines around it that show what it is are old.
    let key = |body: &str| format!("-----BEGIN {0}-----\n{body}\n-----END {0}-----", "PRIVATE KEY");
    text(&key("old demo body"));
    change(33);
    home.pass(1);
    text(&key("new demo body"));
    let found = change(34);
    assert!(found.contains("New and changed lines of visits.txt: left out") && !found.contains("demo body"), "{found}");
    home.pass(1);

    // What an older Eva remembered has no marks, so the whole text comes once.
    home.db.open_conn().unwrap().execute("UPDATE routine_watches SET known='{\"visits.txt\":{\"size\":12,\"changed\":1}}'", []).unwrap();
    text("Lighthouse 8");
    assert!(change(13).contains("Text of visits.txt:\nLighthouse 8"), "{}", row("found"));
    assert_eq!(home.view(&id).seen.unwrap().text, "visits.txt");
}

#[test]
fn only_public_pages_can_be_watched() {
    let home = Home::new();
    for bad in ["", "http://example.com", "https://127.0.0.1/a", "https://router.local", "https://user:pw@example.com", "file:///etc/hosts", "https://example.com:8443/"] {
        assert!(watch::address(&home.db, bad).is_err(), "{bad}");
    }
    let schedule = RoutineSchedule { kind: ScheduleKind::PageChanges, time: None, hours: Some(0), when: None, on: Some("example.com".into()) };
    assert!(validate_input(&home.db, &RoutineInput::of("W", "Look.", "eva", &schedule), None).is_err());
}

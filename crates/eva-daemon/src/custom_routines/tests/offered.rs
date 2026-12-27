//! What a model is offered in each of the four ways in which an agent starts to work: a message in
//! its chat, the clock, "Run now" and a new file in a folder that a routine watches.
use super::handing::Model;
use super::*;

const WAYS: [&str; 4] = ["chat", "clock", "run now", "new file"];
/// A chat of someone who still uses the engine without tools.
const OLDER_CHAT: &str = "older chat";
/// A page in which a chat goes on that never named a model, such as one from before the choice.
const PAGE: &str = "page";

struct Home {
    dir: std::path::PathBuf,
    work: tempfile::TempDir,
    db: EvaDb,
    cfg: Arc<EvaConfig>,
    clock: FakeClock,
    /// The model chosen for the agent, and the hosted one that is first in Eva's order.
    own: Model,
    hosted: Model,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Home {
    /// `lanes` stands for the own model and for the hosted one.
    fn new(options: &serde_json::Value, lanes: impl Fn(&str, &str) -> String) -> Self {
        let (dir, db) = temp_db();
        crate::activity::init_schema(&db).unwrap();
        let (own, hosted) = (Model::new(&[]), Model::new(&[]));
        let omp = dir.join("omp");
        std::fs::write(&omp, format!("#!/bin/sh\ntouch {}\n", dir.join("asked-omp").display())).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(&omp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let cfg = format!(
            "chat_engine=\"harness\"\n[routines]\nretry_after_secs=0\n[models.tier3_codex_wrapper]\nomp_bin='{}'\n{}",
            omp.display(),
            lanes(&hosted.url, &own.url)
        );
        let conn = db.open_conn().unwrap();
        conn.execute(
            "INSERT INTO dots(id,name,role,capability,model_tier,instructions,schedule_cron,enabled,updated_at)
             VALUES('agent-reader','Reader','Reads letters','read_only','tier0_local_gpu','','',1,'')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('agent-reader',1,'key',1,0,?1)", [options.to_string()]).unwrap();
        drop(conn);
        let cfg = Arc::new(toml::from_str(&cfg).unwrap());
        crate::fake_model::with_room(&cfg, &db);
        Self { dir, work: tempfile::tempdir().unwrap(), db, cfg, clock: FakeClock::fixed(Utc::now(), 0, "UTC"), own, hosted }
    }

    fn routine(&self, kind: ScheduleKind, hours: Option<u32>, on: Option<String>) -> CustomRoutineRecord {
        let schedule = RoutineSchedule { kind, time: None, hours, when: None, on };
        let input = RoutineInput::of("Letters", "What is new in my mail?", "agent-reader", &schedule);
        let mut ready = validate_input(&self.db, &input, None).ok().unwrap();
        can_start(&self.db, None, &mut ready.schedule, &self.clock).unwrap();
        let id = create_routine(&self.db, ready, &self.clock).unwrap().id;
        get_record(&self.db, &id).unwrap().unwrap()
    }

    fn later(&self, seconds: i64) {
        self.clock.set_utc(self.clock.now_utc() + ChronoDuration::seconds(seconds));
    }

    /// Let the agent work once. Returns whether it got an answer.
    fn works(&self, way: &str) -> bool {
        let done = |run: mpsc::Receiver<CustomRoutineRun>| run.recv_timeout(Duration::from_secs(20)).unwrap().outcome == "done";
        match way {
            "chat" | OLDER_CHAT | PAGE => {
                let mut cfg = EvaConfig::clone(&self.cfg);
                let mut db = self.db.clone();
                db.reviewed_agent_revision = (way == PAGE).then_some(1);
                if way == OLDER_CHAT {
                    cfg.chat_engine = crate::config::ChatEngine::Classic;
                }
                let rec = crate::activity::TurnRecorder::start(&self.db, "agent-reader", "", Box::new(|_| ()));
                let say = "What is new in my mail?";
                crate::activity::run_turn_recorded(&cfg, &db, "agent-reader", "", "owner", say, &crate::router::no_progress, &rec).is_ok()
            }
            "clock" => {
                self.routine(ScheduleKind::EveryHours, Some(1), None);
                self.later(3601);
                done(tick_custom(&self.cfg, &self.db, &self.clock, None).remove(0))
            }
            "run now" => {
                let rec = self.routine(ScheduleKind::Manual, None, None);
                match start_custom(&self.cfg, &self.db, &rec, None, None, &self.clock, None).unwrap() {
                    StartCustomResult::Started { done: run, .. } => done(run),
                    _ => panic!("it did not start"),
                }
            }
            _ => {
                // Eva cannot read a PDF herself, so she only hands on its name.
                let inbox = std::fs::canonicalize(self.work.path()).unwrap();
                crate::projects::add_project(&self.db, &inbox, None).unwrap();
                self.routine(ScheduleKind::NewFiles, None, Some(inbox.to_string_lossy().into()));
                let eyes: Arc<dyn watch::Eyes> = Arc::new(watch::OwnEyes { cfg: Arc::clone(&self.cfg), data: self.db.data_dir() });
                for pass in 0..6 {
                    if pass == 1 {
                        std::fs::write(inbox.join("letter.pdf"), "%PDF-1.7 demo").unwrap();
                    }
                    let mut pass = watch::tick(&self.cfg, &self.db, &self.clock, None, &eyes);
                    pass.looks.drain(..).for_each(|look| look.join().unwrap());
                    if let Some(run) = pass.runs.pop() {
                        return done(run);
                    }
                    self.later(30);
                }
                panic!("the file started nothing")
            }
        }
    }

    /// The tools that the own model was offered, and nothing else was asked.
    fn offered(&self, way: &str) -> Vec<String> {
        assert!(self.works(way), "{way}");
        self.nobody_else(way);
        let asked = self.own.asked.lock().unwrap();
        let tools = asked[0]["tools"].as_array().cloned().unwrap_or_default();
        let mut names: Vec<String> = tools.iter().map(|t| t["function"]["name"].as_str().unwrap().to_owned()).collect();
        names.sort();
        names
    }

    fn nobody_else(&self, way: &str) {
        assert_eq!(self.hosted.asked.lock().unwrap().len(), 0, "{way} asked the hosted model");
        assert!(!self.dir.join("asked-omp").exists(), "{way} asked another agent");
    }
}

fn lane(id: &str, url: &str) -> String {
    format!("[[lanes]]\nid=\"{id}\"\nlabel=\"{id}\"\nkind=\"openai\"\nenabled=true\nbase_url=\"{url}\"\nmodel=\"{id}\"\n")
}

fn both(hosted: &str, own: &str) -> String {
    lane("hosted", hosted) + &lane("own", own)
}

const OUTSIDE: [&str; 4] = ["live_lookup", "read_page", "search_web", "start_workbench_run"];

#[test]
fn an_agent_with_its_own_list_gets_only_those_tools_however_it_starts() {
    let model = json!({"engine": "harness", "model": "lane:own"});
    let list = json!({"accounts": [], "servers": [], "skills": []});
    let web = ["read_page", "search_web"];
    let cases: [(serde_json::Value, &[&str]); 4] = [
        (json!({"model": model, "tools": list, "internet": false}), &[]),
        (json!({"model": model, "internet": false}), &[]),
        (json!({"model": model, "tools": list}), &web),
        // As agents were saved before there was a switch.
        (json!({"model": model}), &["live_lookup", "read_page", "search_web"]),
    ];
    // Beside its list there are only Eva's own tools for files, plans and questions. In a chat it
    // can look at a video, with its own model. A routine can suggest something to the person.
    for way in WAYS.into_iter().chain([PAGE]) {
        let more = if way == "chat" || way == PAGE { "watch_video" } else { "propose" };
        let mut own = ["ask_user", "list_dir", more, "read_file", "search_files", "update_todo"];
        own.sort();
        assert_eq!(Home::new(&cases[0].0, both).offered(way), own, "{way}");
    }
    for (options, outside) in cases {
        for way in WAYS.into_iter().chain([PAGE]) {
            let offered = Home::new(&options, both).offered(way);
            let found: Vec<&str> = offered.iter().map(String::as_str).filter(|name| OUTSIDE.contains(name)).collect();
            // The files of a watched folder are private, whatever the agent may do otherwise.
            let expected = if way == "new file" { &[][..] } else { outside };
            assert_eq!(found, expected, "{way} with {options}");
        }
        assert!(Home::new(&options, both).offered(OLDER_CHAT).is_empty());
    }
}

#[test]
fn a_small_window_names_no_tool_that_the_agent_may_not_use() {
    let options = json!({
        "model": {"engine": "harness", "model": "lane:own"}, "context_window": 8192,
        "tools": {"accounts": [], "servers": [], "skills": []}, "internet": false,
    });
    for way in ["chat", PAGE] {
        let home = Home::new(&options, both);
        assert!(home.offered(way).contains(&"load_tools".to_string()), "{way} has nothing that waits");
        let request = &home.own.asked.lock().unwrap()[0];
        assert!(request["tools"].to_string().contains("watch_video"), "{way}: {}", request["tools"]);
        for name in OUTSIDE {
            assert!(!request.to_string().contains(name), "{way} names {name}: {request}");
        }
    }
}

#[test]
fn a_run_by_hand_of_a_folder_routine_is_as_private_as_one_that_a_file_started() {
    let home = Home::new(&json!({"model": {"engine": "harness", "model": "lane:own"}}), both);
    assert!(home.works("new file"));
    let rec = list_records(&home.db).unwrap().remove(0);
    while is_running(&rec.id) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let StartCustomResult::Started { done, .. } = start_custom(&home.cfg, &home.db, &rec, None, None, &home.clock, None).unwrap() else {
        panic!("it did not start")
    };
    assert_eq!(done.recv_timeout(Duration::from_secs(20)).unwrap().outcome, "done");
    let asked = home.own.asked.lock().unwrap();
    assert_eq!(asked.len(), 2);
    for request in asked.iter() {
        assert!(!OUTSIDE.iter().any(|name| request["tools"].to_string().contains(name)), "{}", request["tools"]);
        assert!(!request["messages"][0].to_string().contains("search_web"), "the instructions speak of tools that are not there");
    }
}

#[test]
fn no_other_model_answers_when_the_chosen_one_is_away() {
    let model = json!({"engine": "harness", "model": "lane:own"});
    let options = json!({"model": model});
    for way in WAYS.into_iter().chain([PAGE]) {
        // Nothing listens on this port, and then the model is not there at all.
        for lanes in [|hosted: &str, _: &str| both(hosted, "http://127.0.0.1:9/v1"), |hosted: &str, _: &str| lane("hosted", hosted)] {
            let home = Home::new(&options, lanes);
            assert!(!home.works(way), "{way} was answered");
            home.nobody_else(way);
            home.works(OLDER_CHAT);
            home.nobody_else(OLDER_CHAT);
        }
    }
}

#[test]
fn an_agent_that_keeps_to_its_tools_is_never_handed_to_a_command_line_agent() {
    // Eva's order holds only another program, which would bring tools and sign-ins of its own.
    let list = json!({"accounts": [], "servers": [], "skills": []});
    for options in [json!({"tools": list}), json!({"internet": false})] {
        for way in ["chat", OLDER_CHAT] {
            let mut home = Home::new(&options, |_, _| String::new());
            let bin = home.dir.join("omp").display().to_string();
            let line = format!("[[lanes]]\nid=\"tool\"\nlabel=\"Tool\"\nkind=\"cli\"\nenabled=true\nbin='{bin}'\nargs=[]\n");
            Arc::get_mut(&mut home.cfg).unwrap().lanes = toml::from_str::<EvaConfig>(&line).unwrap().lanes;
            assert!(!home.works(way), "{way} was answered");
            home.nobody_else(way);
        }
    }
}

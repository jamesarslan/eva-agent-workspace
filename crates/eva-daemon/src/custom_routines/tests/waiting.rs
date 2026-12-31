//! A routine that needs a sign-in or an app waits for the person and starts by itself afterwards.
use super::*;
use crate::agent_spaces::steps::{Shown, Status};

const AT: &str = "2026-12-04T";

fn utc(hour_minute: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&format!("{AT}{hour_minute}:00Z")).unwrap().with_timezone(&Utc)
}

struct Home {
    dir: std::path::PathBuf,
    db: EvaDb,
    cfg: Arc<EvaConfig>,
    clock: FakeClock,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Home {
    fn new() -> Self {
        let (dir, db) = temp_db();
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        cfg.routines.late_run_window_mins = 60;
        Self { dir, db, cfg: Arc::new(cfg), clock: FakeClock::fixed(utc("05:00"), 0, "UTC") }
    }
    fn routine(&self, name: &str, kind: ScheduleKind) -> CustomRoutineView {
        let timed = kind != ScheduleKind::AfterRun;
        let schedule = RoutineSchedule {
            kind,
            time: timed.then(|| "07:00".into()),
            hours: None,
            when: (!timed).then_some(AfterRunWhen::Any),
            on: (kind == ScheduleKind::Once).then(|| "2026-12-04".into()),
        };
        let v = ValidatedRoutine {
            name: name.into(),
            prompt: "Read my mail.".into(),
            agent: "eva".into(),
            model: None,
            schedule,
            enabled: true,
            plugins: Vec::new(),
            sites: vec!["mail.example.com".into()],
            browser: Default::default(),
            send_result: None,
            free_search: None,
            apps_only: None,
        };
        create_routine(&self.db, v, &self.clock).unwrap()
    }
    fn needs_sign_in(&self) {
        steps::need(&self.db, "eva", "", "sign_in", &["mail.example.com".into()]).unwrap();
    }
    fn signed_in(&self, at: &str) {
        steps::window(&self.db, "eva", &json!({"sites":[{"host":"mail.example.com","state":"signed_in"}]}));
        self.db.open_conn().unwrap().execute("UPDATE setup_steps SET changed=?1", [format!("{AT}{at}:00.000Z")]).unwrap();
    }
    /// Runs that start when the clock shows this time.
    fn tick(&self, at: &str) -> Vec<CustomRoutineRun> {
        self.clock.set_utc(utc(at));
        let started = tick_custom(&self.cfg, &self.db, &self.clock, None);
        started.into_iter().map(|rx| rx.recv_timeout(Duration::from_secs(20)).unwrap()).collect()
    }
    fn view(&self, id: &str) -> CustomRoutineView {
        build_view(&self.db, &get_record(&self.db, id).unwrap().unwrap(), &self.clock)
    }
}

#[test]
fn a_routine_waits_for_its_sign_in_and_starts_by_itself_afterwards() {
    let home = Home::new();
    home.needs_sign_in();
    let daily = home.routine("Brief", ScheduleKind::Daily);
    assert_eq!(daily.waits, "Waits for the sign-in to mail.example.com");
    assert!(daily.next_run_at.is_none(), "no time is promised");
    // Its time passes. Nothing runs, nothing is called missed and nobody is alarmed.
    assert!(home.tick("07:01").is_empty());
    assert!(home.tick("11:30").is_empty());
    assert!(list_runs(&home.db, &daily.id, 5).is_empty());

    home.signed_in("11:40");
    let view = home.view(&daily.id);
    assert!(view.waits.is_empty() && view.next_run_at.is_some());
    let ran = home.tick("11:41");
    assert_eq!(ran.len(), 1, "the time of today was waited for");
    assert_eq!(ran[0].scheduled_for.as_deref(), Some("2026-12-04T07:00:00+00:00"));
    assert!(home.tick("11:42").is_empty());
}

#[test]
fn only_a_time_that_was_waited_for_is_made_up() {
    // Signed in the next morning: yesterday's time is over, today's comes by itself.
    let home = Home::new();
    home.needs_sign_in();
    let daily = home.routine("Brief", ScheduleKind::Daily);
    home.clock.set_utc(utc("06:00") + ChronoDuration::days(1));
    home.signed_in("06:00");
    home.db.open_conn().unwrap().execute("UPDATE setup_steps SET changed='2026-12-05T06:00:00.000Z'", []).unwrap();
    let started = tick_custom(&home.cfg, &home.db, &home.clock, None);
    let ran: Vec<_> = started.into_iter().map(|rx| rx.recv_timeout(Duration::from_secs(20)).unwrap()).collect();
    assert!(ran.is_empty(), "{ran:?}");
    assert!(list_runs(&home.db, &daily.id, 5).iter().all(|r| r.outcome == "missed"));

    // A one-time routine has no next time, so it runs as soon as it can.
    let home = Home::new();
    home.needs_sign_in();
    home.routine("Once", ScheduleKind::Once);
    assert!(home.tick("08:00").is_empty());
    home.signed_in("16:00");
    assert_eq!(home.tick("16:01").len(), 1);
}

#[test]
fn a_run_that_meets_a_sign_in_page_asks_for_it_again() {
    let home = Home::new();
    home.needs_sign_in();
    let daily = home.routine("Brief", ScheduleKind::Daily);
    home.signed_in("05:30");
    let rec = get_record(&home.db, &daily.id).unwrap().unwrap();
    let state = || steps::of_routine(&home.db, &rec)[0].state;
    let run = |outcome: &str| CustomRoutineRun {
        id: Uuid::new_v4().to_string(),
        routine_id: rec.id.clone(),
        scheduled_for: None,
        trigger: None,
        started_at: (Utc::now() - ChronoDuration::seconds(5)).to_rfc3339_opts(SecondsFormat::Millis, true),
        finished_at: None,
        outcome: outcome.into(),
        summary: "Could not read mail.example.com: it asks for a sign-in.".into(),
        thread_id: rec.thread_id.clone(),
        tools_used: Vec::new(),
        refused: Vec::new(),
        phone: String::new(),
    };
    // The rest of the run worked: the step shows, and the schedule goes on.
    steps::site_answered(&home.db, "eva", "", "mail.example.com", Shown::SignIn);
    assert_eq!(steps::after_run(&home.db, &rec, &run("done")).as_deref(), Some("sign in to mail.example.com"));
    assert_eq!(state(), Status::Failed);
    assert!(home.view(&rec.id).waits.is_empty());
    // It ended because of the sign-in: the schedule waits.
    let failed = run("failed");
    let todo = steps::after_run(&home.db, &rec, &failed).unwrap();
    assert_eq!(state(), Status::Open);
    assert_eq!(home.view(&rec.id).waits, "Waits for the sign-in to mail.example.com");
    // The person finds the button under the message in the chat of the routine.
    steps::tell(&home.db, &rec, &failed, &todo).unwrap();
    let last = home.db.list_messages_for_thread("eva", &rec.thread_id, 5).unwrap().pop().unwrap();
    assert!(last.content.contains("did not finish"));
    let notice = &last.notices[0];
    assert_eq!((notice.kind.as_str(), notice.text.as_str()), ("setup_needed", "Setup not finished: sign in to mail.example.com."));
    assert_eq!(notice.setup.as_deref(), Some(format!("eva/{}", rec.id).as_str()));
    // A page that opens again settles it without a click.
    steps::site_answered(&home.db, "eva", "", "www.mail.example.com", Shown::Page);
    assert_eq!(state(), Status::Done);
}

#[test]
fn work_that_finishes_meanwhile_does_not_start_everything_later() {
    let home = Home::new();
    home.needs_sign_in();
    let after = home.routine("After", ScheduleKind::AfterRun);
    let source = FakeRunSource::new(Some(Vec::new()));
    let mut watcher = RunWatcher::new();
    let mut tick = |runs| {
        source.set(Some(runs));
        tick_after_run(&home.cfg, &home.db, &mut watcher, &source, &home.clock, None)
    };
    tick(Vec::new());
    let one = sample_wb_run("run-1", "done", "Finished");
    assert!(tick(vec![one.clone()]).is_empty());
    let runs = list_runs(&home.db, &after.id, 5);
    assert_eq!((runs[0].outcome.as_str(), runs[0].summary.as_str()), ("skipped", "Waits for the sign-in to mail.example.com."));
    home.signed_in("06:00");
    assert!(tick(vec![one.clone()]).is_empty(), "the old one stays skipped");
    let started = tick(vec![one, sample_wb_run("run-2", "done", "Finished")]);
    assert_eq!(started.len(), 1);
    let _ = started[0].recv_timeout(Duration::from_secs(20));
}

#[test]
fn a_connected_app_reaches_the_routine_that_waited_for_it() {
    let home = Home::new();
    let daily = home.routine("Calendar", ScheduleKind::Daily);
    steps::need(&home.db, "eva", &daily.id, "connect", &["Playwright browser".into()]).unwrap();
    assert_eq!(home.view(&daily.id).waits, "Waits for Playwright browser to be connected");
    assert!(home.tick("07:01").is_empty());
    let store = eva_plugins::PluginStore::with_default_catalog(home.db.data_dir(), eva_plugins::MemoryVault::new()).unwrap();
    let account = store.save_unassigned_account("playwright", "Mine", &Default::default(), &Default::default()).unwrap();
    // The next look connects it, and the time that was waited for runs.
    assert_eq!(home.tick("07:02").len(), 1);
    let rec = get_record(&home.db, &daily.id).unwrap().unwrap();
    assert_eq!(rec.plugins, [account.id]);
    assert!(home.view(&daily.id).waits.is_empty());
}

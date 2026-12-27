use super::*;
use crate::config::SETTINGS_FILE;
use crate::harness_chat::self_care::CheckEvaTool;

const BROKEN: &str = "[server\n";
const GOOD: &str = "owner_name = \"Alex\"\n";

struct Fixture {
    dir: tempfile::TempDir,
    cfg: EvaConfig,
    db: EvaDb,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), BROKEN).unwrap();
        std::fs::write(dir.path().join(eva_doctor::LAST_GOOD_SETTINGS_FILE), GOOD).unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();
        let mut lane = make_openai_lane_cfg("demo", "Demo model", "http://127.0.0.1:9/v1");
        lane.api_key = "private-inline-key".into();
        let mut cfg = EvaConfig { lanes: vec![lane], ..EvaConfig::default() };
        cfg.telegram.owner_chat_id = 777_123;
        Self { dir, cfg, db }
    }

    fn settings(&self) -> String {
        std::fs::read_to_string(self.dir.path().join(SETTINGS_FILE)).unwrap()
    }

    fn context(&self) -> ApprovalContext {
        ApprovalContext {
            cfg: self.cfg.clone(),
            actor: "owner".into(),
            db: self.db.clone(),
            dot_id: "eva".into(),
            thread_id: String::new(),
            turn_id: format!("turn-{}", uuid::Uuid::new_v4().simple()),
            workspace_path: self.dir.path().to_path_buf(),
            wait_timeout: Duration::from_secs(10),
            cancel: Arc::new(AtomicBool::new(false)),
            ui_tx: mpsc::channel().0,
            notices: Default::default(),
            timed_out: Default::default(),
            state: Default::default(),
            lane_read_only: Default::default(),
            access: Default::default(),
            tg_override: None,
        }
    }

    fn tool(&self, approval: PluginApprovalMode, read_only: bool) -> CheckEvaTool {
        CheckEvaTool {
            cfg: self.cfg.clone(),
            db: self.db.clone(),
            actor: "owner".into(),
            approval,
            notices: Default::default(),
            lane_read_only: Arc::new(AtomicBool::new(read_only)),
        }
    }

    fn run(&self, tool: &CheckEvaTool, args: Value) -> ToolOutput {
        let workspace = Workspace::new(self.dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &cancel) };
        tool.run(args, &ctx)
    }

    fn cards(&self) -> Vec<crate::db::ApprovalCard> {
        self.db.list_approvals(50).unwrap()
    }

    /// Ask for the settings repair and answer the card, after `meanwhile` ran.
    fn answer(&self, approve: bool, meanwhile: impl FnOnce()) -> (ToolOutput, crate::db::ApprovalCard) {
        let tool = self.tool(PluginApprovalMode::Interactive(self.context()), false);
        self.answer_with(&tool, approve, meanwhile)
    }

    fn answer_with(
        &self,
        tool: &CheckEvaTool,
        approve: bool,
        meanwhile: impl FnOnce(),
    ) -> (ToolOutput, crate::db::ApprovalCard) {
        let seen = self.cards().len();
        let before = std::fs::read(self.dir.path().join(SETTINGS_FILE)).ok();
        std::thread::scope(|scope| {
            let turn = scope.spawn(|| self.run(tool, json!({ "repair": "settings-file" })));
            let deadline = Instant::now() + Duration::from_secs(8);
            let card = loop {
                let cards = self.cards();
                if let Some(card) = cards.iter().find(|c| c.status == "pending").filter(|_| cards.len() > seen) {
                    break card.clone();
                }
                assert!(Instant::now() < deadline, "no approval card appeared");
                std::thread::sleep(Duration::from_millis(20));
            };
            let now = std::fs::read(self.dir.path().join(SETTINGS_FILE)).ok();
            assert_eq!(now, before, "nothing changes before the answer");
            meanwhile();
            let who = crate::approvals_exec::Decider { actor: "owner".into(), via: "test".into() };
            crate::approvals_exec::decide(&self.cfg, &self.db, &card.id, approve, None, &who, None).unwrap();
            (turn.join().unwrap(), card)
        })
    }
}

#[test]
fn check_eva_explains_problems_and_leaves_out_secrets() {
    let mut f = Fixture::new();
    f.cfg.lanes.push(crate::config::LaneConfig {
        label: "Cloud (demo-project)".into(),
        kind: "vertex".into(),
        project_id: "demo-project".into(),
        enabled: false,
        ..f.cfg.lanes[0].clone()
    });
    let out = f.run(&f.tool(PluginApprovalMode::Interactive(f.context()), true), json!({}));
    assert!(!out.is_error, "{out:?}");
    for expected in ["(id settings-file)", "line 1", "A repair is available", "Demo model", "Start the model server", "chat engine:", "Cloud (Google project) (off)"] {
        assert!(out.content.contains(expected), "missing {expected}: {}", out.content);
    }
    for private in ["private-inline-key", "777123", "127.0.0.1:9/v1", "demo-project"] {
        assert!(!out.content.contains(private), "{private}: {}", out.content);
    }
    assert!(f.cards().is_empty(), "looking asks for nothing");
}

#[test]
fn a_repaired_file_asks_for_a_restart_while_eva_runs_with_other_settings() {
    let mut f = Fixture::new();
    let loaded = crate::settings_health::load_or_last_good(f.dir.path()).unwrap();
    f.cfg.settings_watch = crate::settings_health::SettingsWatch::started(f.dir.path(), &loaded);
    let row = |f: &Fixture| {
        let report = crate::self_check::report(&f.cfg, f.dir.path(), true).unwrap();
        report.rows.into_iter().find(|r| r.id == "settings-file").unwrap()
    };
    assert_eq!(row(&f).status, eva_doctor::Status::Fail);
    std::fs::write(f.dir.path().join(SETTINGS_FILE), "owner_name = \"Sam\"\n").unwrap();
    let waiting = row(&f);
    assert_eq!(waiting.status, eva_doctor::Status::Warn, "{waiting:?}");
    assert!(waiting.fix.contains("`eva service restart`") && waiting.repair.is_none(), "{waiting:?}");
    std::fs::write(f.dir.path().join(SETTINGS_FILE), GOOD).unwrap();
    assert_eq!(row(&f).status, eva_doctor::Status::Ok);
}

#[test]
fn a_repair_from_chat_runs_only_after_the_owner_approves_it() {
    let f = Fixture::new();
    let (out, card) = f.answer(false, || {});
    assert!(out.is_error && out.content.contains("Nothing was changed"), "{out:?}");
    assert_eq!(f.settings(), BROKEN);
    let shown = format!("{card:?}");
    assert!(shown.contains("Repair Eva: Settings file") && shown.contains("last settings that worked"), "{shown}");

    // The answer covers the files as shown, not what they became in the meantime.
    let (out, _) = f.answer(true, || std::fs::write(f.dir.path().join(SETTINGS_FILE), "[chat\n").unwrap());
    assert!(out.is_error && out.content.contains("changed while the question was open"), "{out:?}");
    std::fs::write(f.dir.path().join(SETTINGS_FILE), BROKEN).unwrap();

    let (out, _) = f.answer(true, || {});
    assert!(!out.is_error && out.content.contains("repaired"), "{out:?}");
    assert_eq!(f.settings(), GOOD);
    assert!(f.db.list_audit(20).unwrap().iter().any(|a| a.action == "doctor_repair"));

    let again = f.run(&f.tool(PluginApprovalMode::Interactive(f.context()), false), json!({ "repair": "settings-file" }));
    assert!(again.content.contains("Nothing was changed"), "{again:?}");
}

#[cfg(unix)]
#[test]
fn a_second_repair_in_one_turn_asks_again() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let file = f.dir.path().join(SETTINGS_FILE);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&file).is_ok() {
        return; // The administrator can read every file.
    }
    let turn = f.tool(PluginApprovalMode::Interactive(f.context()), false);
    let (out, card) = f.answer_with(&turn, true, || {});
    let shown = format!("{card:?}");
    assert!(shown.contains("private to your account") && !shown.contains("last settings that worked"), "{shown}");
    assert!(!out.is_error && out.content.contains("Another repair is available"), "{out:?}");
    assert_eq!(f.settings(), BROKEN, "the first yes covers only the permissions");

    let (out, card) = f.answer_with(&turn, true, || {});
    assert!(format!("{card:?}").contains("last settings that worked"), "{card:?}");
    assert!(!out.is_error, "{out:?}");
    assert_eq!(f.settings(), GOOD);
    assert_eq!(f.cards().len(), 2);
}

#[test]
fn routines_and_read_only_models_cannot_repair() {
    let f = Fixture::new();
    let refused: Arc<Mutex<Vec<String>>> = Default::default();
    let routine = f.tool(PluginApprovalMode::Unattended { refused: Arc::clone(&refused) }, false);
    let out = f.run(&routine, json!({ "repair": "settings-file" }));
    assert!(out.is_error && out.content.contains("runs unattended"), "{out:?}");
    assert_eq!(refused.lock().unwrap().len(), 1);

    let backup = f.tool(PluginApprovalMode::Interactive(f.context()), true);
    let out = f.run(&backup, json!({ "repair": "settings-file" }));
    assert!(out.is_error && out.content.contains("read-only"), "{out:?}");

    let out = f.run(&f.tool(PluginApprovalMode::Interactive(f.context()), false), json!({ "repair": "../secrets.env" }));
    assert!(out.is_error && out.content.contains("no repair named"), "{out:?}");
    assert!(f.cards().is_empty());
    assert_eq!(f.settings(), BROKEN);
}

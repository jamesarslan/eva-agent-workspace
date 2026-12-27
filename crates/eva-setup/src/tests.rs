use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eva_doctor::{DoctorError, Row, Status};
use eva_endpoints::{AuthState, DescribedEndpoint, ModelInfo, Protocols, ScanResult};
use tempfile::TempDir;

use crate::host::{CommandOutput, Platform, SetupHost};
use crate::plan::{
    apply, plan_setup, plan_uninstall, PlanStep, SetupOptions, SetupPlan, StepAction, StepId,
    StepOutcome, UninstallOptions, CONFIG_FILE_NAME, TOKEN_ENV_KEY, TOKEN_FILE_NAME,
};
use crate::service::{
    autostart_status_for, is_autostart_registered, is_autostart_registered_for,
    system_service_logs, system_service_restart, system_service_restart_for, system_service_start,
    system_service_start_for, system_service_stop, system_service_stop_for, AutostartStatus,
};
use crate::units::{
    derived_launchd_label, derived_systemd_unit_name, derived_windows_task_name,
    launchd_plist_path, launchd_plist_path_for, parse_launchd_plist_target,
    parse_systemd_unit_target, parse_windows_task_target, render_config_with_options,
    render_launchd_plist, render_launchd_plist_with_label, render_systemd_unit, systemd_unit_path,
    systemd_unit_path_for, windows_create_task_args, windows_delete_task_args,
    windows_end_task_args, windows_query_task_args, windows_run_task_args, windows_task_tr,
    ChatEngineChoice, FreehandConfigOptions, FreehandDetection, SYSTEMD_UNIT_NAME,
    WINDOWS_TASK_NAME,
};

struct FakeHost {
    platform: Platform,
    home: PathBuf,
    modes: Mutex<HashMap<PathBuf, u32>>,
    commands: Mutex<Vec<(String, Vec<String>)>>,
    random_fill: Vec<u8>,
    scan_result: ScanResult,
    doctor_rows: Vec<Row>,
    fail_write_for: Option<PathBuf>,
    windows_task_installed: AtomicBool,
    windows_tasks: Mutex<HashMap<String, String>>,
    busy_ports: HashSet<u16>,
    command_stdout: Option<String>,
    freehand: Option<FreehandDetection>,
    _tmp: TempDir,
}

impl FakeHost {
    fn new(platform: Platform) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).expect("create fake home");
        Self {
            platform,
            home,
            modes: Mutex::new(HashMap::new()),
            commands: Mutex::new(Vec::new()),
            random_fill: (0u8..32u8).map(|i| i.wrapping_mul(7).wrapping_add(0xa5)).collect(),
            scan_result: ScanResult {
                endpoints: Vec::new(),
                hints: Vec::new(),
            },
            doctor_rows: vec![Row::ok("data-dir", "Data folder", "Looks good.")],
            fail_write_for: None,
            windows_task_installed: AtomicBool::new(false),
            windows_tasks: Mutex::new(HashMap::new()),
            busy_ports: HashSet::new(),
            command_stdout: None,
            freehand: None,
            _tmp: tmp,
        }
    }

    fn data_dir(&self) -> PathBuf {
        self.home.join(".eva-runtime")
    }

    fn daemon_bin(&self) -> PathBuf {
        match self.platform {
            Platform::Windows => PathBuf::from(r"C:\Program Files\Eva\eva-d.exe"),
            Platform::Linux | Platform::MacOs => PathBuf::from("/usr/local/bin/eva-d"),
        }
    }

    fn recorded_commands(&self) -> Vec<(String, Vec<String>)> {
        self.commands.lock().unwrap().clone()
    }

    fn clear_commands(&self) {
        self.commands.lock().unwrap().clear();
    }

    fn recorded_mode(&self, path: &Path) -> Option<u32> {
        self.modes.lock().unwrap().get(path).copied()
    }

    fn set_recorded_mode(&self, path: &Path, mode: u32) {
        self.modes.lock().unwrap().insert(path.to_path_buf(), mode);
    }
}

impl SetupHost for FakeHost {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn home_dir(&self) -> PathBuf {
        self.home.clone()
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        fs::read_to_string(path)
    }

    fn create_dir_all(&self, path: &Path, owner_only: bool) -> io::Result<()> {
        fs::create_dir_all(path)?;
        if self.platform != Platform::Windows {
            let mode = if owner_only { 0o700 } else { 0o755 };
            self.set_mode(path, mode)?;
        }
        Ok(())
    }

    fn write_file(&self, path: &Path, content: &str, owner_only: bool) -> io::Result<()> {
        if self.fail_write_for.as_deref() == Some(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "simulated permission denied",
            ));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, content)?;
        if self.platform != Platform::Windows {
            let mode = if owner_only { 0o600 } else { 0o644 };
            self.set_mode(path, mode)?;
        }
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)?;
        self.modes.lock().unwrap().remove(path);
        Ok(())
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir_all(path)?;
        self.modes
            .lock()
            .unwrap()
            .retain(|k, _| !k.starts_with(path));
        Ok(())
    }

    fn path_mode(&self, path: &Path) -> io::Result<Option<u32>> {
        if self.platform == Platform::Windows {
            return Ok(None);
        }
        if let Some(&mode) = self.modes.lock().unwrap().get(path) {
            return Ok(Some(mode));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(path)?;
            Ok(Some(meta.permissions().mode() & 0o777))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Ok(Some(0o755))
        }
    }

    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        if self.platform == Platform::Windows {
            panic!("set_mode must not be called on Windows");
        }
        self.modes
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), mode & 0o777);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    }

    fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        self.commands.lock().unwrap().push((
            program.to_string(),
            args.iter().map(|s| (*s).to_string()).collect(),
        ));
        if program == "schtasks" {
            let tn = args
                .windows(2)
                .find(|w| w[0] == "/TN")
                .map(|w| w[1].to_string());
            let tr = args
                .windows(2)
                .find(|w| w[0] == "/TR")
                .map(|w| w[1].to_string());
            match args.first().copied() {
                Some("/Query") => {
                    if let Some(name) = tn.as_deref() {
                        if let Some(cmd) = self.windows_tasks.lock().unwrap().get(name) {
                            return Ok(CommandOutput {
                                success: true,
                                status_code: Some(0),
                                stdout: format!("TaskName: \\{name}\nTask To Run: {cmd}\n"),
                                stderr: String::new(),
                            });
                        }
                    }
                    if tn.as_deref() == Some(WINDOWS_TASK_NAME)
                        && self.windows_task_installed.load(Ordering::SeqCst)
                    {
                        return Ok(CommandOutput::ok());
                    }
                    return Ok(CommandOutput {
                        success: false,
                        status_code: Some(1),
                        stdout: String::new(),
                        stderr: "ERROR: The system cannot find the file specified.".to_string(),
                    });
                }
                Some("/Create") => {
                    if let (Some(name), Some(cmd)) = (tn.clone(), tr) {
                        if !self.windows_tasks.lock().unwrap().is_empty()
                            || name != WINDOWS_TASK_NAME
                        {
                            self.windows_tasks.lock().unwrap().insert(name, cmd);
                            return Ok(CommandOutput::ok());
                        }
                    }
                    self.windows_task_installed.store(true, Ordering::SeqCst);
                    return Ok(CommandOutput::ok());
                }
                Some("/Delete") => {
                    if let Some(name) = tn.as_deref() {
                        self.windows_tasks.lock().unwrap().remove(name);
                    }
                    if tn.as_deref() == Some(WINDOWS_TASK_NAME) {
                        self.windows_task_installed.store(false, Ordering::SeqCst);
                    }
                    return Ok(CommandOutput::ok());
                }
                _ => {}
            }
        }
        let mut out = CommandOutput::ok();
        if let Some(ref text) = self.command_stdout {
            out.stdout = text.clone();
        }
        Ok(out)
    }

    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
        for (i, slot) in buf.iter_mut().enumerate() {
            *slot = self.random_fill[i % self.random_fill.len()];
        }
        Ok(())
    }

    fn is_port_free(&self, _host: &str, port: u16) -> bool {
        !self.busy_ports.contains(&port)
    }

    fn scan_endpoints(&self) -> ScanResult {
        self.scan_result.clone()
    }

    fn run_doctor(&self) -> Result<Vec<Row>, DoctorError> {
        Ok(self.doctor_rows.clone())
    }

    fn detect_freehand(&self) -> Option<FreehandDetection> {
        self.freehand.clone()
    }
}

fn sample_endpoint(
    base: &str,
    label: &str,
    auth: AuthState,
    models: Vec<ModelInfo>,
) -> DescribedEndpoint {
    DescribedEndpoint {
        base: base.to_string(),
        port: Some(11434),
        kind: "ollama".to_string(),
        label: label.to_string(),
        auth,
        models,
        protocols: Protocols {
            chat: Some(true),
            responses: None,
            messages: None,
        },
        late_system: None,
        compat: BTreeMap::new(),
        warnings: Vec::new(),
        connection_id: String::new(),
    }
}

#[test]
fn linux_full_setup_and_idempotence() {
    let host = FakeHost::new(Platform::Linux);
    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());

    let plan1 = plan_setup(&host, &opts);
    assert_eq!(plan1.platform, Platform::Linux);
    assert_eq!(plan1.steps.len(), 6);
    assert_eq!(plan1.steps[0].id, StepId::DataDir);
    assert!(!plan1.steps[0].done);
    assert_eq!(plan1.steps[1].id, StepId::ConfigFile);
    assert!(!plan1.steps[1].done);
    assert_eq!(plan1.steps[2].id, StepId::AuthToken);
    assert!(!plan1.steps[2].done);
    assert_eq!(plan1.steps[3].id, StepId::AutoStart);
    assert!(!plan1.steps[3].done);
    assert_eq!(plan1.steps[4].id, StepId::LocalModelScan);
    assert!(!plan1.steps[4].done);
    assert!(plan1.steps[4].note);
    assert!(plan1.steps[4].to_string().starts_with("[note]"));
    assert!(plan1.steps[4].description.contains("First steps"));
    assert_eq!(plan1.steps[5].id, StepId::DoctorCheck);
    assert!(!plan1.steps[5].done);

    let report1 = apply(&host, &plan1);
    assert!(report1.all_ok());
    assert_eq!(report1.results[0].outcome, StepOutcome::Applied);
    assert_eq!(report1.results[1].outcome, StepOutcome::Applied);
    assert_eq!(report1.results[2].outcome, StepOutcome::Applied);
    assert_eq!(report1.results[3].outcome, StepOutcome::Applied);
    assert_eq!(report1.results[4].outcome, StepOutcome::Note);
    assert_eq!(report1.results[4].outcome.as_str(), "note");
    assert_eq!(
        serde_json::to_string(&report1.results[4].outcome).unwrap(),
        "\"note\""
    );
    assert_eq!(report1.results[5].outcome, StepOutcome::Applied);

    // Permissions & contents
    assert_eq!(host.recorded_mode(&opts.data_dir), Some(0o700));
    assert_eq!(
        host.recorded_mode(&opts.data_dir.join(TOKEN_FILE_NAME)),
        Some(0o600)
    );
    let unit_path = systemd_unit_path(&host.home_dir());
    assert_eq!(
        fs::read_to_string(&unit_path).unwrap(),
        render_systemd_unit(&opts.daemon_bin, &opts.data_dir)
    );
    assert_eq!(
        host.recorded_commands(),
        vec![
            (
                "systemctl".into(),
                vec!["--user".into(), "daemon-reload".into()]
            ),
            (
                "systemctl".into(),
                vec!["--user".into(), "enable".into(), SYSTEMD_UNIT_NAME.into()]
            ),
        ]
    );

    let config_before = fs::read_to_string(opts.data_dir.join(CONFIG_FILE_NAME)).unwrap();
    let token_before = fs::read_to_string(opts.data_dir.join(TOKEN_FILE_NAME)).unwrap();

    // Second plan + apply changes nothing
    host.clear_commands();
    let plan2 = plan_setup(&host, &opts);
    for step in &plan2.steps[..4] {
        assert!(step.done, "expected step {} to be done on second run", step.id);
    }
    assert!(plan2.steps[4].note);
    assert!(!plan2.steps[4].done);
    let report2 = apply(&host, &plan2);
    assert!(report2.all_ok());
    for res in &report2.results[..4] {
        assert_eq!(res.outcome, StepOutcome::AlreadyDone);
    }
    assert_eq!(report2.results[4].outcome, StepOutcome::Note);
    assert!(host.recorded_commands().is_empty());
    assert_eq!(
        fs::read_to_string(opts.data_dir.join(CONFIG_FILE_NAME)).unwrap(),
        config_before
    );
    assert_eq!(
        fs::read_to_string(opts.data_dir.join(TOKEN_FILE_NAME)).unwrap(),
        token_before
    );

    // Re-applying the original plan1 also changes nothing
    let report_reapply = apply(&host, &plan1);
    assert!(report_reapply.all_ok());
    for res in &report_reapply.results[..4] {
        assert_eq!(res.outcome, StepOutcome::AlreadyDone);
    }
    assert_eq!(report_reapply.results[4].outcome, StepOutcome::Note);
    assert!(host.recorded_commands().is_empty());
}

#[test]
fn linux_tightens_loose_data_dir_permissions() {
    let host = FakeHost::new(Platform::Linux);
    let data_dir = host.data_dir();
    fs::create_dir_all(&data_dir).unwrap();
    host.set_recorded_mode(&data_dir, 0o755);

    let opts = SetupOptions::new(&data_dir, host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    assert_eq!(plan.steps[0].id, StepId::DataDir);
    assert!(!plan.steps[0].done);
    assert!(matches!(
        plan.steps[0].action,
        StepAction::TightenDataDir { .. }
    ));

    let report = apply(&host, &plan);
    assert!(report.all_ok());
    assert_eq!(report.results[0].outcome, StepOutcome::Applied);
    assert_eq!(host.recorded_mode(&data_dir), Some(0o700));

    let plan2 = plan_setup(&host, &opts);
    assert!(plan2.steps[0].done);
}

#[test]
fn macos_setup_idempotence_and_uninstall() {
    let host = FakeHost::new(Platform::MacOs);
    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());

    let plan = plan_setup(&host, &opts);
    assert_eq!(plan.platform, Platform::MacOs);
    let report = apply(&host, &plan);
    assert!(report.all_ok());

    let plist_path = launchd_plist_path(&host.home_dir());
    assert_eq!(
        fs::read_to_string(&plist_path).unwrap(),
        render_launchd_plist(&opts.daemon_bin, &opts.data_dir)
    );
    assert_eq!(
        host.recorded_commands(),
        vec![(
            "launchctl".into(),
            vec![
                "load".into(),
                "-w".into(),
                plist_path.to_string_lossy().into_owned()
            ]
        )]
    );

    // Uninstall without removing data dir
    host.clear_commands();
    let uplan = plan_uninstall(&host, &UninstallOptions::new(&opts.data_dir));
    assert!(!uplan.steps[0].done);
    assert!(uplan.steps[1].note);
    assert!(!uplan.steps[1].done);
    let ureport = apply(&host, &uplan);
    assert!(ureport.all_ok());
    assert_eq!(ureport.results[0].outcome, StepOutcome::Applied);
    assert_eq!(ureport.results[1].outcome, StepOutcome::Note);
    assert!(!plist_path.exists());
    assert!(opts.data_dir.join(CONFIG_FILE_NAME).exists());
    assert!(opts.data_dir.join(TOKEN_FILE_NAME).exists());
    assert_eq!(
        host.recorded_commands(),
        vec![(
            "launchctl".into(),
            vec![
                "unload".into(),
                "-w".into(),
                plist_path.to_string_lossy().into_owned()
            ]
        )]
    );
}

#[test]
fn windows_rules_data_dir_inheritance_and_schtasks_autostart() {
    let host = FakeHost::new(Platform::Windows);
    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());

    let plan = plan_setup(&host, &opts);
    assert_eq!(plan.platform, Platform::Windows);
    // Data folder mentions Windows profile inheritance and does not pretend mode 700
    assert!(plan.steps[0].description.contains("inherits the user profile's protection"));
    assert!(!plan.steps[0].description.contains("mode 700"));
    // AutoStart plans the per-user Windows sign-in scheduled task
    assert!(!plan.steps[3].done);
    assert!(plan.steps[3].description.contains("scheduled task"));
    assert!(plan.steps[3].description.contains(WINDOWS_TASK_NAME));
    assert_eq!(
        host.recorded_commands(),
        vec![("schtasks".into(), windows_query_task_args())]
    );

    host.clear_commands();
    let report = apply(&host, &plan);
    assert!(report.all_ok());
    assert_eq!(report.results[0].outcome, StepOutcome::Applied);
    assert_eq!(report.results[1].outcome, StepOutcome::Applied);
    assert_eq!(report.results[2].outcome, StepOutcome::Applied);
    assert_eq!(report.results[3].outcome, StepOutcome::Applied);
    assert_eq!(
        host.recorded_commands(),
        vec![
            ("schtasks".into(), windows_query_task_args()),
            (
                "schtasks".into(),
                windows_create_task_args(&opts.daemon_bin, &opts.data_dir)
            ),
        ]
    );

    // Second plan: data dir, config, token, and scheduled task are already done
    host.clear_commands();
    let plan2 = plan_setup(&host, &opts);
    assert!(plan2.steps[0].done);
    assert!(plan2.steps[1].done);
    assert!(plan2.steps[2].done);
    assert!(plan2.steps[3].done);
    assert_eq!(
        host.recorded_commands(),
        vec![("schtasks".into(), windows_query_task_args())]
    );

    host.clear_commands();
    let report2 = apply(&host, &plan2);
    assert!(report2.all_ok());
    assert_eq!(report2.results[3].outcome, StepOutcome::AlreadyDone);
    assert!(host.recorded_commands().is_empty());

    // Uninstall on Windows: removes the scheduled task via schtasks /Delete, keeps data dir
    host.clear_commands();
    let uplan = plan_uninstall(&host, &UninstallOptions::new(&opts.data_dir));
    assert!(!uplan.steps[0].done);
    assert!(uplan.steps[1].note);
    assert!(!uplan.steps[1].done);
    host.clear_commands();
    let ureport = apply(&host, &uplan);
    assert!(ureport.all_ok());
    assert_eq!(ureport.results[0].outcome, StepOutcome::Applied);
    assert_eq!(ureport.results[1].outcome, StepOutcome::Note);
    assert!(opts.data_dir.exists());
    assert_eq!(
        host.recorded_commands(),
        vec![
            ("schtasks".into(), windows_query_task_args()),
            ("schtasks".into(), windows_delete_task_args()),
        ]
    );

    // Second uninstall is a no-op
    host.clear_commands();
    let uplan2 = plan_uninstall(&host, &UninstallOptions::new(&opts.data_dir));
    assert!(uplan2.steps[0].done);
    assert!(uplan2.steps[1].note);
}

#[test]
fn never_overwrites_existing_config_or_token() {
    let host = FakeHost::new(Platform::Linux);
    let data_dir = host.data_dir();
    fs::create_dir_all(&data_dir).unwrap();
    host.set_recorded_mode(&data_dir, 0o700);

    let cfg_path = data_dir.join(CONFIG_FILE_NAME);
    let tok_path = data_dir.join(TOKEN_FILE_NAME);
    let custom_cfg = "# custom user config\n[server]\nbind = \"127.0.0.1:9999\"\n";
    let custom_tok = "EVA_API_BEARER_TOKEN=existing-user-token-kept\n";
    fs::write(&cfg_path, custom_cfg).unwrap();
    fs::write(&tok_path, custom_tok).unwrap();
    fs::write(data_dir.join("eva.db"), b"sqlite").unwrap();

    let opts = SetupOptions::new(&data_dir, host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    assert!(plan.steps[1].done);
    assert!(plan.steps[1].description.contains("kept"));
    assert!(plan.steps[2].done);
    assert!(plan.steps[2].description.contains("kept"));

    let report = apply(&host, &plan);
    assert!(report.all_ok());
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), custom_cfg);
    assert_eq!(fs::read_to_string(&tok_path).unwrap(), custom_tok);

    // Even a stale/forced plan cannot overwrite existing files
    let forced = SetupPlan {
        platform: Platform::Linux,
        steps: vec![
            PlanStep {
                id: StepId::ConfigFile,
                description: "stale config write".into(),
                done: false,
                skipped: false,
                note: false,
                action: StepAction::WriteDefaultConfig {
                    path: cfg_path.clone(),
                    local_model: None,
                    port: 4310,
                    chat_engine: ChatEngineChoice::Harness,
                    freehand: None,
                },
            },
            PlanStep {
                id: StepId::AuthToken,
                description: "stale token write".into(),
                done: false,
                skipped: false,
                note: false,
                action: StepAction::CreateAuthToken {
                    path: tok_path.clone(),
                },
            },
        ],
        freehand: None,
        harnesses: Vec::new(),
    };
    let forced_report = apply(&host, &forced);
    assert_eq!(forced_report.results[0].outcome, StepOutcome::AlreadyDone);
    assert_eq!(forced_report.results[1].outcome, StepOutcome::AlreadyDone);
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), custom_cfg);
    assert_eq!(fs::read_to_string(&tok_path).unwrap(), custom_tok);
}

#[test]
fn token_never_leaks_into_plans_results_debug_display_json_or_errors() {
    let mut host = FakeHost::new(Platform::Linux);
    host.random_fill = vec![0xde, 0xad, 0xbe, 0xef];
    let expected_token = "deadbeef".repeat(8);

    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    let report = apply(&host, &plan);
    assert!(report.all_ok());

    // Token file was written with the expected value and owner-only mode
    let tok_path = opts.data_dir.join(TOKEN_FILE_NAME);
    let on_disk = fs::read_to_string(&tok_path).unwrap();
    assert_eq!(on_disk, format!("{TOKEN_ENV_KEY}={expected_token}\n"));
    assert_eq!(host.recorded_mode(&tok_path), Some(0o600));

    // Token value (and even a short prefix) must never appear anywhere in plan or report outputs
    let prefix = &expected_token[..16];
    let surfaces = [
        format!("{plan:?}"),
        format!("{plan}"),
        serde_json::to_string(&plan).unwrap(),
        format!("{report:?}"),
        format!("{report}"),
        serde_json::to_string(&report).unwrap(),
    ];
    for surface in &surfaces {
        assert!(
            !surface.contains(&expected_token) && !surface.contains(prefix),
            "token leaked into output: {surface}"
        );
    }

    // Result detail says only where it is stored
    assert!(report.results[2]
        .detail
        .contains(&tok_path.display().to_string()));

    // Also verify write failure never leaks the token
    let mut err_host = FakeHost::new(Platform::Linux);
    err_host.random_fill = vec![0xca, 0xfe, 0xba, 0xbe];
    let err_token_prefix = "cafebabecafebabe";
    let err_tok_path = err_host.data_dir().join(TOKEN_FILE_NAME);
    err_host.fail_write_for = Some(err_tok_path);

    let err_opts = SetupOptions::new(err_host.data_dir(), err_host.daemon_bin());
    let err_plan = plan_setup(&err_host, &err_opts);
    let err_report = apply(&err_host, &err_plan);
    assert!(!err_report.all_ok());
    assert_eq!(err_report.results[2].outcome, StepOutcome::Failed);
    let err_debug = format!("{err_report:?}");
    let err_display = format!("{err_report}");
    assert!(!err_debug.contains(err_token_prefix));
    assert!(!err_display.contains(err_token_prefix));
}

#[test]
fn endpoint_scan_offers_first_healthy_local_server() {
    let mut host = FakeHost::new(Platform::Linux);
    host.scan_result = ScanResult {
        endpoints: vec![
            // Auth required -> skipped
            sample_endpoint(
                "http://127.0.0.1:8000/v1",
                "Locked Server",
                AuthState::Required,
                vec![ModelInfo {
                    id: "secret-model".into(),
                    context: None,
                    loaded: Some(true),
                }],
            ),
            // No models -> skipped
            sample_endpoint(
                "http://127.0.0.1:8080/v1",
                "Empty Server",
                AuthState::None,
                Vec::new(),
            ),
            // First healthy server; prefers the loaded model
            sample_endpoint(
                "http://127.0.0.1:11434/v1",
                "Ollama",
                AuthState::None,
                vec![
                    ModelInfo {
                        id: "unloaded-model".into(),
                        context: None,
                        loaded: Some(false),
                    },
                    ModelInfo {
                        id: "qwen2.5:7b".into(),
                        context: Some(32768),
                        loaded: Some(true),
                    },
                ],
            ),
        ],
        hints: Vec::new(),
    };

    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    assert!(plan.steps[4].description.contains("Ollama"));
    assert!(plan.steps[4].description.contains("qwen2.5:7b"));

    let report = apply(&host, &plan);
    assert!(report.all_ok());

    let cfg = fs::read_to_string(opts.data_dir.join(CONFIG_FILE_NAME)).unwrap();
    assert!(cfg.contains("[[lanes]]"));
    assert!(cfg.contains("id = \"local\""));
    assert!(cfg.contains("kind = \"openai\""));
    assert!(cfg.contains("enabled = true"));
    assert!(cfg.contains("base_url = \"http://127.0.0.1:11434/v1\""));
    assert!(cfg.contains("model = \"qwen2.5:7b\""));
    assert!(!cfg.contains("[models."));
}

#[test]
fn closing_doctor_check_carries_items_needing_attention() {
    let mut host = FakeHost::new(Platform::Linux);
    host.doctor_rows = vec![
        Row::ok("data-dir", "Data folder", "Ready."),
        Row::new("gpu", "GPU", Status::Warn, "No GPU detected.", "CPU mode will be used."),
        Row::new("ports", "Ports", Status::Fail, "Port 4310 in use.", "Stop the other process."),
    ];

    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    let report = apply(&host, &plan);
    assert!(report.all_ok());

    let attention = report.attention_rows();
    assert_eq!(attention.len(), 2);
    assert_eq!(attention[0].id, "gpu");
    assert_eq!(attention[1].id, "ports");
}

#[test]
fn uninstall_keeps_data_by_default_and_removes_when_asked() {
    let host = FakeHost::new(Platform::Linux);
    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());
    let setup_plan = plan_setup(&host, &opts);
    assert!(apply(&host, &setup_plan).all_ok());

    let unit_path = systemd_unit_path(&host.home_dir());
    assert!(unit_path.exists());
    assert!(opts.data_dir.join(CONFIG_FILE_NAME).exists());
    assert!(opts.data_dir.join(TOKEN_FILE_NAME).exists());

    // Default uninstall: removes start-up unit, keeps data folder + config + token
    host.clear_commands();
    let uplan1 = plan_uninstall(&host, &UninstallOptions::new(&opts.data_dir));
    assert!(!uplan1.steps[0].done);
    assert!(uplan1.steps[1].note);
    assert!(!uplan1.steps[1].done);
    let ureport1 = apply(&host, &uplan1);
    assert!(ureport1.all_ok());
    assert!(!unit_path.exists());
    assert!(opts.data_dir.join(CONFIG_FILE_NAME).exists());
    assert!(opts.data_dir.join(TOKEN_FILE_NAME).exists());
    assert_eq!(
        host.recorded_commands(),
        vec![
            (
                "systemctl".into(),
                vec!["--user".into(), "disable".into(), SYSTEMD_UNIT_NAME.into()]
            ),
            (
                "systemctl".into(),
                vec!["--user".into(), "daemon-reload".into()]
            ),
        ]
    );

    // Second default uninstall is a no-op
    host.clear_commands();
    let uplan2 = plan_uninstall(&host, &UninstallOptions::new(&opts.data_dir));
    assert!(uplan2.steps[0].done);
    assert!(uplan2.steps[1].note);
    assert!(!uplan2.steps[1].done);
    let ureport2 = apply(&host, &uplan2);
    assert!(ureport2.all_ok());
    assert!(host.recorded_commands().is_empty());

    // Explicit data folder removal
    let mut remove_all = UninstallOptions::new(&opts.data_dir);
    remove_all.remove_data_dir = true;
    let uplan3 = plan_uninstall(&host, &remove_all);
    assert!(uplan3.steps[0].done);
    assert!(!uplan3.steps[1].done);
    let ureport3 = apply(&host, &uplan3);
    assert!(ureport3.all_ok());
    assert_eq!(ureport3.results[1].outcome, StepOutcome::Applied);
    assert!(!opts.data_dir.exists());
}

#[test]
fn first_time_setup_picks_next_free_port_when_4310_is_in_use() {
    let mut host = FakeHost::new(Platform::Linux);
    host.busy_ports.insert(4310);

    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    assert!(
        plan.steps[1]
            .description
            .contains("Port 4310 is in use, so Eva will listen on 4311"),
        "description was: {}",
        plan.steps[1].description
    );

    let report = apply(&host, &plan);
    assert!(report.all_ok());
    let cfg = fs::read_to_string(opts.data_dir.join(CONFIG_FILE_NAME)).unwrap();
    assert!(cfg.contains("bind = \"127.0.0.1:4311\""), "cfg:\n{cfg}");

    // Also skips several busy ports up to +20.
    let mut host2 = FakeHost::new(Platform::Linux);
    for port in 4310..4315 {
        host2.busy_ports.insert(port);
    }
    let opts2 = SetupOptions::new(host2.data_dir(), host2.daemon_bin());
    let plan2 = plan_setup(&host2, &opts2);
    assert!(plan2.steps[1]
        .description
        .contains("Port 4310 is in use, so Eva will listen on 4315"));
    assert!(apply(&host2, &plan2).all_ok());
    let cfg2 = fs::read_to_string(opts2.data_dir.join(CONFIG_FILE_NAME)).unwrap();
    assert!(cfg2.contains("bind = \"127.0.0.1:4315\""));
}

#[test]
fn existing_config_with_busy_port_warns_and_never_changes() {
    let mut host = FakeHost::new(Platform::Linux);
    host.busy_ports.insert(4310);
    let data_dir = host.data_dir();
    fs::create_dir_all(&data_dir).unwrap();
    host.set_recorded_mode(&data_dir, 0o700);
    let cfg_path = data_dir.join(CONFIG_FILE_NAME);
    let original = "[server]\nbind = \"127.0.0.1:4310\"\n";
    fs::write(&cfg_path, original).unwrap();
    fs::write(data_dir.join("eva.db"), b"sqlite").unwrap();

    let opts = SetupOptions::new(&data_dir, host.daemon_bin());
    let plan = plan_setup(&host, &opts);
    assert!(plan.steps[1].done);
    assert!(
        plan.steps[1].description.contains("Warning:")
            && plan.steps[1].description.contains("4310"),
        "expected busy port warning, got: {}",
        plan.steps[1].description
    );
    assert!(apply(&host, &plan).all_ok());
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), original);
}

#[test]
fn no_autostart_is_marked_left_out_and_uses_outcome_wording() {
    let mut host = FakeHost::new(Platform::Linux);
    let data_dir = host.data_dir();
    fs::create_dir_all(&data_dir).unwrap();
    host.set_recorded_mode(&data_dir, 0o700);
    host.scan_result = ScanResult {
        endpoints: vec![sample_endpoint(
            "http://127.0.0.1:11434/v1",
            "Ollama",
            AuthState::None,
            vec![ModelInfo {
                id: "qwen2.5:7b".into(),
                context: Some(32768),
                loaded: Some(true),
            }],
        )],
        hints: Vec::new(),
    };

    let mut opts = SetupOptions::new(&data_dir, host.daemon_bin());
    opts.install_autostart = false;

    let plan = plan_setup(&host, &opts);
    assert!(
        plan.steps[0]
            .description
            .contains("The data folder is private to you"),
        "data dir step: {}",
        plan.steps[0].description
    );
    assert!(plan.steps[3].skipped);
    assert!(!plan.steps[3].done);
    assert!(format!("{}", plan.steps[3]).starts_with("[left out]"));
    assert!(
        plan.steps[4]
            .description
            .contains("Eva will use the model server found on this computer: Ollama"),
        "model step: {}",
        plan.steps[4].description
    );

    let report = apply(&host, &plan);
    assert!(report.all_ok());
    assert_eq!(report.results[3].outcome, StepOutcome::Skipped);
}

#[test]
fn system_service_commands_dispatch_per_platform() {
    // Linux systemd
    let mut linux = FakeHost::new(Platform::Linux);
    linux.command_stdout = Some("line 1\nline 2\n".to_string());
    assert!(!is_autostart_registered(&linux));
    let unit = systemd_unit_path(&linux.home_dir());
    linux.write_file(&unit, "[Unit]\n", false).unwrap();
    assert!(is_autostart_registered(&linux));
    assert!(system_service_start(&linux).is_ok());
    assert!(system_service_stop(&linux).is_ok());
    assert!(system_service_restart(&linux).is_ok());
    let logs = system_service_logs(&linux, 25).unwrap();
    assert_eq!(logs, "line 1\nline 2\n");
    assert_eq!(
        linux.recorded_commands(),
        vec![
            (
                "systemctl".into(),
                vec!["--user".into(), "start".into(), SYSTEMD_UNIT_NAME.into()]
            ),
            (
                "systemctl".into(),
                vec!["--user".into(), "stop".into(), SYSTEMD_UNIT_NAME.into()]
            ),
            (
                "systemctl".into(),
                vec!["--user".into(), "restart".into(), SYSTEMD_UNIT_NAME.into()]
            ),
            (
                "journalctl".into(),
                vec![
                    "--user".into(),
                    "-u".into(),
                    SYSTEMD_UNIT_NAME.into(),
                    "-n".into(),
                    "25".into(),
                    "--no-pager".into(),
                ]
            ),
        ]
    );

    // macOS launchd
    let mut mac = FakeHost::new(Platform::MacOs);
    mac.command_stdout = Some("a\nb\nc\n".to_string());
    let plist = launchd_plist_path(&mac.home_dir());
    mac.write_file(&plist, "<plist/>", false).unwrap();
    assert!(is_autostart_registered(&mac));
    assert!(system_service_start(&mac).is_ok());
    assert!(system_service_stop(&mac).is_ok());
    assert!(system_service_restart(&mac).is_ok());
    let mac_logs = system_service_logs(&mac, 2).unwrap();
    assert_eq!(mac_logs, "b\nc\n");
    let plist_str = plist.to_string_lossy().into_owned();
    assert_eq!(
        mac.recorded_commands()[..4],
        vec![
            (
                "launchctl".into(),
                vec!["load".into(), "-w".into(), plist_str.clone()]
            ),
            ("launchctl".into(), vec!["unload".into(), plist_str.clone()]),
            ("launchctl".into(), vec!["unload".into(), plist_str.clone()]),
            (
                "launchctl".into(),
                vec!["load".into(), "-w".into(), plist_str]
            ),
        ]
    );

    // Windows Task Scheduler
    let win = FakeHost::new(Platform::Windows);
    assert!(!is_autostart_registered(&win));
    win.windows_task_installed.store(true, Ordering::SeqCst);
    assert!(is_autostart_registered(&win));
    win.clear_commands();
    assert!(system_service_start(&win).is_ok());
    assert!(system_service_stop(&win).is_ok());
    assert!(system_service_restart(&win).is_ok());
    assert_eq!(
        win.recorded_commands(),
        vec![
            ("schtasks".into(), windows_run_task_args()),
            ("schtasks".into(), windows_end_task_args()),
            ("schtasks".into(), windows_end_task_args()),
            ("schtasks".into(), windows_run_task_args()),
        ]
    );
}

#[test]
fn unit_parsers_roundtrip_all_platforms() {
    let bin = Path::new("/opt/My Apps/eva-d");
    let data = Path::new("/home/user/Eva Data");
    let systemd = render_systemd_unit(bin, data);
    let parsed_sys = parse_systemd_unit_target(&systemd);
    assert!(parsed_sys.matches_both(bin, data));

    let plist = render_launchd_plist_with_label("dev.eva.daemon.12345678", bin, data);
    let parsed_mac = parse_launchd_plist_target(&plist);
    assert!(parsed_mac.matches_both(bin, data));

    let win_bin = Path::new(r"C:\Program Files\Eva\eva-d.exe");
    let win_data = Path::new(r"C:\Users\user\EvaData");
    let tr = windows_task_tr(win_bin, win_data);
    let parsed_win = parse_windows_task_target(&format!("Task To Run: {tr}\n"));
    assert!(parsed_win.matches_both(win_bin, win_data));
}

#[test]
fn linux_foreign_unit_is_never_overwritten_stopped_or_removed() {
    let host = FakeHost::new(Platform::Linux);
    let other_data = host.home_dir().join(".eva-other");
    let other_bin = PathBuf::from("/opt/other/eva-d");
    let default_unit = systemd_unit_path(&host.home_dir());
    let foreign_content = render_systemd_unit(&other_bin, &other_data);
    host.write_file(&default_unit, &foreign_content, false).unwrap();

    let my_data = host.home_dir().join(".eva-mine");
    let my_bin = host.daemon_bin();

    // Service status & controls must recognise OtherCopy and refuse to act
    assert!(matches!(
        autostart_status_for(&host, &my_data),
        AutostartStatus::OtherCopy { .. }
    ));
    assert!(!is_autostart_registered_for(&host, &my_data));
    assert!(system_service_start_for(&host, &my_data, Some(&my_bin)).is_err());
    assert!(system_service_stop_for(&host, &my_data, Some(&my_bin)).is_err());
    assert!(system_service_restart_for(&host, &my_data, Some(&my_bin)).is_err());
    assert!(host.recorded_commands().is_empty());

    // Uninstall before setup must not touch the foreign unit
    let uplan_before = plan_uninstall(&host, &UninstallOptions::new(&my_data));
    assert!(uplan_before.steps[0].note);
    assert!(!uplan_before.steps[0].done);
    assert!(uplan_before.steps[0].description.contains("different data folder"));
    let ureport_before = apply(&host, &uplan_before);
    assert!(ureport_before.all_ok());
    assert_eq!(ureport_before.results[0].outcome, StepOutcome::Note);
    assert_eq!(fs::read_to_string(&default_unit).unwrap(), foreign_content);
    assert!(host.recorded_commands().is_empty());

    // Setup plans a distinct derived unit and leaves the default unit untouched
    let opts = SetupOptions::new(&my_data, &my_bin);
    let plan = plan_setup(&host, &opts);
    assert!(!plan.steps[3].done);
    let derived_name = derived_systemd_unit_name(&my_data);
    let derived_path = systemd_unit_path_for(&host.home_dir(), &derived_name);
    assert!(
        plan.steps[3].description.contains(&derived_name),
        "expected derived unit name in plan: {}",
        plan.steps[3].description
    );
    let report = apply(&host, &plan);
    assert!(report.all_ok());
    assert_eq!(fs::read_to_string(&default_unit).unwrap(), foreign_content);
    assert!(derived_path.exists());
    assert_eq!(
        fs::read_to_string(&derived_path).unwrap(),
        render_systemd_unit(&my_bin, &my_data)
    );

    // Service controls now act on the derived unit, and refuse a different eva-d binary
    host.clear_commands();
    assert!(is_autostart_registered_for(&host, &my_data));
    assert!(system_service_start_for(&host, &my_data, Some(&my_bin)).is_ok());
    assert!(system_service_stop_for(&host, &my_data, Some(&my_bin)).is_ok());
    assert!(system_service_restart_for(&host, &my_data, Some(&my_bin)).is_ok());
    assert_eq!(
        host.recorded_commands(),
        vec![
            (
                "systemctl".into(),
                vec!["--user".into(), "start".into(), derived_name.clone()]
            ),
            (
                "systemctl".into(),
                vec!["--user".into(), "stop".into(), derived_name.clone()]
            ),
            (
                "systemctl".into(),
                vec!["--user".into(), "restart".into(), derived_name.clone()]
            ),
        ]
    );
    host.clear_commands();
    let wrong_bin = PathBuf::from("/opt/wrong/eva-d");
    assert!(system_service_start_for(&host, &my_data, Some(&wrong_bin)).is_err());
    assert!(system_service_stop_for(&host, &my_data, Some(&wrong_bin)).is_err());
    assert!(system_service_restart_for(&host, &my_data, Some(&wrong_bin)).is_err());
    assert!(host.recorded_commands().is_empty());

    // Uninstall removes only the derived unit and keeps the foreign unit intact
    let uplan = plan_uninstall(&host, &UninstallOptions::new(&my_data));
    assert!(!uplan.steps[0].done);
    assert!(apply(&host, &uplan).all_ok());
    assert!(!derived_path.exists());
    assert_eq!(fs::read_to_string(&default_unit).unwrap(), foreign_content);
}

#[test]
fn linux_different_binary_in_default_unit_offers_derived_unit() {
    let host = FakeHost::new(Platform::Linux);
    let my_data = host.data_dir();
    let old_bin = PathBuf::from("/opt/old-eva/eva-d");
    let new_bin = PathBuf::from("/opt/new-eva/eva-d");
    let default_unit = systemd_unit_path(&host.home_dir());
    let old_content = render_systemd_unit(&old_bin, &my_data);
    host.write_file(&default_unit, &old_content, false).unwrap();

    let opts = SetupOptions::new(&my_data, &new_bin);
    let plan = plan_setup(&host, &opts);
    assert!(!plan.steps[3].done);
    let derived_name = derived_systemd_unit_name(&my_data);
    assert!(plan.steps[3].description.contains(&derived_name));
    assert!(apply(&host, &plan).all_ok());
    // Original unit for the other binary is never overwritten
    assert_eq!(fs::read_to_string(&default_unit).unwrap(), old_content);
    let derived_path = systemd_unit_path_for(&host.home_dir(), &derived_name);
    assert!(derived_path.exists());
}

#[test]
fn macos_and_windows_foreign_units_are_protected() {
    // macOS
    let mac = FakeHost::new(Platform::MacOs);
    let other_data = mac.home_dir().join(".eva-other");
    let default_plist = launchd_plist_path(&mac.home_dir());
    let foreign_plist = render_launchd_plist(&mac.daemon_bin(), &other_data);
    mac.write_file(&default_plist, &foreign_plist, false).unwrap();

    let my_data = mac.home_dir().join(".eva-mine");
    let opts = SetupOptions::new(&my_data, mac.daemon_bin());
    let plan = plan_setup(&mac, &opts);
    let derived_label = derived_launchd_label(&my_data);
    let derived_plist = launchd_plist_path_for(&mac.home_dir(), &derived_label);
    assert!(plan.steps[3].description.contains(&derived_label));
    assert!(apply(&mac, &plan).all_ok());
    assert_eq!(fs::read_to_string(&default_plist).unwrap(), foreign_plist);
    assert!(derived_plist.exists());
    assert!(fs::read_to_string(&derived_plist)
        .unwrap()
        .contains(&derived_label));

    let uplan = plan_uninstall(&mac, &UninstallOptions::new(&my_data));
    assert!(apply(&mac, &uplan).all_ok());
    assert!(!derived_plist.exists());
    assert_eq!(fs::read_to_string(&default_plist).unwrap(), foreign_plist);

    // Windows
    let win = FakeHost::new(Platform::Windows);
    let other_win_data = win.home_dir().join(".eva-other");
    win.windows_tasks.lock().unwrap().insert(
        WINDOWS_TASK_NAME.to_string(),
        windows_task_tr(&win.daemon_bin(), &other_win_data),
    );
    let my_win_data = win.home_dir().join(".eva-second");
    assert!(matches!(
        autostart_status_for(&win, &my_win_data),
        AutostartStatus::OtherCopy { .. }
    ));
    assert!(system_service_stop_for(&win, &my_win_data, None).is_err());

    let wopts = SetupOptions::new(&my_win_data, win.daemon_bin());
    let wplan = plan_setup(&win, &wopts);
    let derived_task = derived_windows_task_name(&my_win_data);
    assert!(wplan.steps[3].description.contains(&derived_task));
    assert!(apply(&win, &wplan).all_ok());
    assert!(win.windows_tasks.lock().unwrap().contains_key(WINDOWS_TASK_NAME));
    assert!(win.windows_tasks.lock().unwrap().contains_key(&derived_task));

    let wuplan = plan_uninstall(&win, &UninstallOptions::new(&my_win_data));
    assert!(apply(&win, &wuplan).all_ok());
    assert!(win.windows_tasks.lock().unwrap().contains_key(WINDOWS_TASK_NAME));
    assert!(!win.windows_tasks.lock().unwrap().contains_key(&derived_task));
}

#[test]
fn first_time_setup_writes_chat_engine_harness_and_preserves_existing_config() {
    let host = FakeHost::new(Platform::Linux);
    let data_dir = host.data_dir();
    let config_path = data_dir.join(CONFIG_FILE_NAME);

    let mut opts = SetupOptions::new(&data_dir, host.daemon_bin());
    opts.install_autostart = false;
    let plan = plan_setup(&host, &opts);
    assert!(apply(&host, &plan).all_ok());

    let created = fs::read_to_string(&config_path).expect("eva.toml created");
    assert!(
        created.contains("chat_engine = \"harness\""),
        "expected chat_engine = \"harness\" in:\n{created}"
    );
    assert!(
        created.contains("\"classic\""),
        "expected comment mentioning \"classic\" in:\n{created}"
    );

    // Replace eva.toml with a custom existing configuration (classic) and re-run setup.
    let custom = "# Existing user config\nchat_engine = \"classic\"\n\n[server]\nbind = \"127.0.0.1:4310\"\n";
    fs::write(&config_path, custom).unwrap();
    let plan2 = plan_setup(&host, &opts);
    assert!(apply(&host, &plan2).all_ok());
    assert_eq!(fs::read_to_string(&config_path).unwrap(), custom);
}

#[test]
fn detects_freehand_and_surfaces_it_alongside_eva_harness() {
    let mut host = FakeHost::new(Platform::Linux);
    host.freehand = Some(FreehandDetection {
        binary: PathBuf::from("/home/user/.local/bin/freehand"),
        version: Some("freehand 0.1.3".into()),
        ready: true,
        note: "Microsoft FreeHand (freehand 0.1.3) found at /home/user/.local/bin/freehand.".into(),
    });

    let opts = SetupOptions::new(host.data_dir(), host.daemon_bin());
    let plan = plan_setup(&host, &opts);

    assert!(plan.freehand.is_some());
    assert_eq!(plan.harnesses.len(), 2);
    assert_eq!(plan.harnesses[0].id, "harness");
    assert!(plan.harnesses[0].available && plan.harnesses[0].recommended);
    assert_eq!(plan.harnesses[1].id, "freehand");
    assert!(plan.harnesses[1].available && plan.harnesses[1].recommended);

    let harness_step = plan
        .steps
        .iter()
        .find(|s| s.id == StepId::HarnessScan)
        .expect("harness_scan note step when FreeHand is detected");
    assert!(harness_step.note);
    assert!(harness_step.description.contains("Microsoft FreeHand"));
    assert!(harness_step.description.contains("optional recommended"));
}

#[test]
fn setup_writes_freehand_chat_engine_and_freehand_toml_block() {
    let mut host = FakeHost::new(Platform::Linux);
    host.freehand = Some(FreehandDetection {
        binary: PathBuf::from("/home/user/.local/bin/freehand"),
        version: Some("freehand 0.1.3".into()),
        ready: true,
        note: "Microsoft FreeHand found.".into(),
    });

    let data_dir = host.data_dir();
    let mut opts = SetupOptions::new(&data_dir, host.daemon_bin())
        .with_chat_engine(ChatEngineChoice::Freehand)
        .with_freehand(FreehandConfigOptions {
            enabled: true,
            model: Some("gpt-6-sol".into()),
            effort: Some("high".into()),
            provider: Some("openai-responses".into()),
            local_lane: Some("local".into()),
        });
    opts.install_autostart = false;

    let plan = plan_setup(&host, &opts);
    assert!(apply(&host, &plan).all_ok());

    let cfg = fs::read_to_string(data_dir.join(CONFIG_FILE_NAME)).expect("eva.toml");
    assert!(cfg.contains("chat_engine = \"freehand\""), "{cfg}");
    assert!(cfg.contains("[freehand]\nenabled = true"), "{cfg}");
    assert!(cfg.contains("model = \"gpt-6-sol\""), "{cfg}");
    assert!(cfg.contains("effort = \"high\""), "{cfg}");
    assert!(cfg.contains("provider = \"openai-responses\""), "{cfg}");
    assert!(cfg.contains("local_lane = \"local\""), "{cfg}");

    // Also verify ChatEngineChoice::Harness + explicit [freehand] config works cleanly.
    let hybrid_cfg = render_config_with_options(
        None,
        4310,
        ChatEngineChoice::Harness,
        Some(&FreehandConfigOptions {
            enabled: true,
            model: None,
            effort: Some("medium".into()),
            provider: Some("openai-chat".into()),
            local_lane: Some("local".into()),
        }),
    );
    assert!(hybrid_cfg.contains("chat_engine = \"harness\""), "{hybrid_cfg}");
    assert!(hybrid_cfg.contains("[freehand]\nenabled = true"), "{hybrid_cfg}");
    assert!(hybrid_cfg.contains("effort = \"medium\""), "{hybrid_cfg}");
    assert!(hybrid_cfg.contains("provider = \"openai-chat\""), "{hybrid_cfg}");
    assert!(hybrid_cfg.contains("local_lane = \"local\""), "{hybrid_cfg}");
}

#[test]
fn existing_config_adds_missing_chat_engine_and_free_port() {
    // 1. Terminal first (`eva lanes add`), setup second in a new folder with 4310 busy:
    //    adds chat_engine = "harness" and picks free port 4311 while keeping the lane.
    let mut host = FakeHost::new(Platform::Linux);
    host.busy_ports.insert(4310);
    let data_dir = host.data_dir();
    fs::create_dir_all(&data_dir).unwrap();
    host.set_recorded_mode(&data_dir, 0o700);
    let cfg_path = data_dir.join(CONFIG_FILE_NAME);
    let lane_only = "\
[[lanes]]
id = \"demo\"
kind = \"openai\"
enabled = true
base_url = \"http://127.0.0.1:8080/v1\"
model = \"demo-model\"
";
    fs::write(&cfg_path, lane_only).unwrap();

    let mut opts = SetupOptions::new(&data_dir, host.daemon_bin());
    opts.install_autostart = false;
    let plan = plan_setup(&host, &opts);
    assert!(!plan.steps[1].done, "step should add missing defaults: {:?}", plan.steps[1]);
    assert!(plan.steps[1].description.contains("4311"), "{}", plan.steps[1].description);
    let report = apply(&host, &plan);
    assert!(report.all_ok(), "{report:?}");
    let updated = fs::read_to_string(&cfg_path).unwrap();
    assert!(updated.contains("chat_engine = \"harness\""), "{updated}");
    assert!(updated.contains("bind = \"127.0.0.1:4311\""), "{updated}");
    assert!(updated.contains("id = \"demo\""), "{updated}");
    // Re-running setup now keeps the file untouched.
    let plan_again = plan_setup(&host, &opts);
    assert!(plan_again.steps[1].done, "{:?}", plan_again.steps[1]);
    assert!(apply(&host, &plan_again).all_ok());
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), updated);

    // 2. An Eva that already ran, and may run now on 4310: her file stays as it is.
    let mut host_used = FakeHost::new(Platform::Linux);
    host_used.busy_ports.insert(4310);
    let used_dir = host_used.data_dir();
    fs::create_dir_all(&used_dir).unwrap();
    host_used.set_recorded_mode(&used_dir, 0o700);
    fs::write(used_dir.join("eva.db"), b"sqlite").unwrap();
    fs::write(used_dir.join(CONFIG_FILE_NAME), lane_only).unwrap();
    let mut opts_used = SetupOptions::new(&used_dir, host_used.daemon_bin());
    opts_used.install_autostart = false;
    let plan_used = plan_setup(&host_used, &opts_used);
    assert!(apply(&host_used, &plan_used).all_ok());
    let used_cfg = fs::read_to_string(used_dir.join(CONFIG_FILE_NAME)).unwrap();
    assert_eq!(used_cfg, lane_only);

    // 3. Existing config that explicitly sets chat_engine = "classic" without [server]:
    //    keeps classic and adds free port.
    let mut host_classic = FakeHost::new(Platform::Linux);
    host_classic.busy_ports.insert(4310);
    let classic_dir = host_classic.data_dir();
    fs::create_dir_all(&classic_dir).unwrap();
    host_classic.set_recorded_mode(&classic_dir, 0o700);
    fs::write(
        classic_dir.join(CONFIG_FILE_NAME),
        format!("chat_engine = \"classic\"\n\n{lane_only}"),
    )
    .unwrap();
    let mut opts_classic = SetupOptions::new(&classic_dir, host_classic.daemon_bin());
    opts_classic.install_autostart = false;
    let plan_classic = plan_setup(&host_classic, &opts_classic);
    assert!(apply(&host_classic, &plan_classic).all_ok());
    let classic_cfg = fs::read_to_string(classic_dir.join(CONFIG_FILE_NAME)).unwrap();
    assert!(classic_cfg.contains("chat_engine = \"classic\""), "{classic_cfg}");
    assert!(!classic_cfg.contains("chat_engine = \"harness\""), "{classic_cfg}");
    assert!(classic_cfg.contains("bind = \"127.0.0.1:4311\""), "{classic_cfg}");
}

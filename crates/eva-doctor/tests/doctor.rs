use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eva_doctor::checks::{
    check_clis, check_data_dir, check_docker, check_google_signin, check_gpu, check_lane_key,
    check_local_model, check_ports, check_proxy, check_settings_file, check_sign_in_token,
    check_ssh, check_ssh_kex, check_vault, probe_google_signin, GoogleSignInState, LaneKeySource,
    LaneKeySpec, NO_SIGN_IN_TOKEN_MSG,
};
#[cfg(unix)]
use eva_doctor::env::run_command_discard_stdout;
use eva_doctor::env::{can_write_in, CommandOutcome};
use eva_doctor::{
    counts, first_line, local_text_with_timeout, quote_path, render, run, strip_verbatim_path,
    strip_verbatim_prefix, to_json, AgentEntry, Counts, FolderTotal, HostEnv, Os, ProcessIdentity, RealEnv, Row,
    Status, VaultInfo,
};

const AGENTS: &[&str] = &["OMP", "Pi", "Claude Code", "Codex", "Hermes", "opencode", "Antigravity"];
const HINT: &str =
    "To use pi in your own terminals, run: echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc";

fn make_agent(name: &str, path: &str, on_path: bool, version: &str, hint: &str) -> AgentEntry {
    AgentEntry {
        name: name.to_string(),
        installed: !path.is_empty(),
        path: path.to_string(),
        on_path,
        version: version.to_string(),
        hint: hint.to_string(),
        error: String::new(),
    }
}

fn uninstalled_agent(name: &str) -> AgentEntry {
    make_agent(name, "", true, "", "")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("{prefix}-{pid}-{id}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

type RunHandler = Box<dyn Fn(&[&str]) -> (Option<i32>, String)>;

struct FakeEnv {
    os: Os,
    arch: String,
    data_dir: PathBuf,
    home_dir: Option<PathBuf>,
    everything: bool,
    found: HashMap<String, String>,
    files: HashMap<String, String>,
    existing_files: HashSet<String>,
    ports: HashSet<u16>,
    page: String,
    local_pages: HashMap<(u16, String), String>,
    processes: HashMap<u32, ProcessIdentity>,
    failed_probe: bool,
    env_vars: HashMap<String, String>,
    free_bytes: Option<u64>,
    copies: FolderTotal,
    writable_override: Option<bool>,
    kept_out: bool,
    dir_mode_override: Option<Option<u32>>,
    file_mode_override: Option<Option<u32>>,
    vault: VaultInfo,
    vault_secrets: Option<HashSet<String>>,
    discard_outcome: Option<CommandOutcome>,
    model_owned: bool,
    wsl_docker: bool,
    agents: Vec<AgentEntry>,
    panic_on_agents: bool,
    fallback: (Option<i32>, String),
    answers: HashMap<String, RunHandler>,
    calls: RefCell<Vec<Vec<String>>>,
    read_calls: RefCell<Vec<PathBuf>>,
}

impl FakeEnv {
    fn new(tmp: &Path) -> Self {
        let data = tmp.join("data");
        let home = tmp.join("home");
        fs::create_dir_all(&data).expect("create data dir");
        fs::create_dir_all(&home).expect("create home dir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&data, fs::Permissions::from_mode(0o700));
            let _ = fs::set_permissions(&home, fs::Permissions::from_mode(0o700));
        }
        Self {
            os: Os::Linux,
            arch: "arm64".to_string(),
            data_dir: data,
            home_dir: Some(home),
            everything: false,
            found: HashMap::new(),
            files: HashMap::new(),
            existing_files: HashSet::new(),
            ports: HashSet::new(),
            page: String::new(),
            local_pages: HashMap::new(),
            processes: HashMap::new(),
            failed_probe: false,
            env_vars: HashMap::new(),
            free_bytes: Some(100 * 1024 * 1024 * 1024),
            copies: FolderTotal { complete: true, ..Default::default() },
            writable_override: None,
            kept_out: false,
            dir_mode_override: None,
            file_mode_override: None,
            vault: VaultInfo {
                kind: "keyring.backends.macOS.Keyring".to_string(),
                name: "Keyring label".to_string(),
            },
            vault_secrets: None,
            discard_outcome: None,
            model_owned: false,
            wsl_docker: false,
            agents: AGENTS.iter().map(|&n| uninstalled_agent(n)).collect(),
            panic_on_agents: false,
            fallback: (Some(1), String::new()),
            answers: HashMap::new(),
            calls: RefCell::new(Vec::new()),
            read_calls: RefCell::new(Vec::new()),
        }
    }

    fn set_answer(&mut self, program: &str, code: Option<i32>, text: &str) {
        let text = text.to_string();
        self.answers.insert(
            program.to_string(),
            Box::new(move |_| (code, text.clone())),
        );
    }

    fn set_answer_fn<F>(&mut self, program: &str, f: F)
    where
        F: Fn(&[&str]) -> (Option<i32>, String) + 'static,
    {
        self.answers.insert(program.to_string(), Box::new(f));
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.borrow().clone()
    }
}

impl HostEnv for FakeEnv {
    fn os(&self) -> Os {
        self.os
    }

    fn arch(&self) -> &str {
        &self.arch
    }

    fn run(&self, argv: &[&str], _timeout: Duration) -> (Option<i32>, String) {
        self.calls
            .borrow_mut()
            .push(argv.iter().map(|s| (*s).to_string()).collect());
        let name = argv
            .first()
            .and_then(|s| Path::new(s).file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("");
        if let Some(handler) = self.answers.get(name) {
            handler(argv)
        } else {
            self.fallback.clone()
        }
    }

    fn run_discard_stdout(&self, argv: &[&str], timeout: Duration) -> CommandOutcome {
        if let Some(outcome) = &self.discard_outcome {
            self.calls
                .borrow_mut()
                .push(argv.iter().map(|s| (*s).to_string()).collect());
            return outcome.clone();
        }
        match self.run(argv, timeout) {
            (Some(code), text) => CommandOutcome::Exited { code, stderr: text },
            (None, _) => CommandOutcome::TimedOut,
        }
    }

    fn which(&self, name: &str) -> Option<String> {
        if let Some(v) = self.found.get(name) {
            return if v.is_empty() { None } else { Some(v.clone()) };
        }
        if self.everything {
            return Some(format!("/usr/bin/{name}"));
        }
        None
    }

    fn read_file(&self, path: &Path) -> Option<String> {
        self.read_calls.borrow_mut().push(path.to_path_buf());
        self.files.get(&path.to_string_lossy().into_owned()).cloned()
    }

    fn is_file(&self, path: &Path) -> bool {
        self.existing_files
            .contains(&path.to_string_lossy().into_owned())
    }

    fn listening(&self, port: u16) -> bool {
        self.ports.contains(&port)
    }

    fn local_text(&self, port: u16, path: &str) -> String {
        if let Some(body) = self.local_pages.get(&(port, path.to_string())) {
            return body.clone();
        }
        self.page.clone()
    }

    fn env_var(&self, name: &str) -> Option<String> {
        self.env_vars.get(name).cloned()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.home_dir.clone()
    }

    fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    fn ensure_writable(&self, dir: &Path) -> bool {
        if let Some(v) = self.writable_override {
            return v;
        }
        can_write_in(dir)
    }

    fn is_kept_out(&self, _dir: &Path) -> bool {
        self.kept_out
    }

    fn dir_mode(&self, dir: &Path) -> Option<u32> {
        if let Some(v) = self.dir_mode_override {
            return v;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(dir).ok().map(|m| m.permissions().mode())
        }
        #[cfg(not(unix))]
        {
            let _ = dir;
            None
        }
    }

    fn file_mode(&self, path: &Path) -> Option<u32> {
        if let Some(v) = self.file_mode_override {
            return v;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.permissions().mode())
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }

    fn free_bytes(&self, _dir: &Path) -> Option<u64> {
        self.free_bytes
    }

    fn folder_total(&self, dir: &Path) -> FolderTotal {
        assert!(dir.ends_with("data/worktrees"));
        self.copies
    }

    fn probe_vault(&self) -> VaultInfo {
        self.vault.clone()
    }

    fn vault_has_secret(&self, key: &str) -> Option<bool> {
        self.vault_secrets.as_ref().map(|set| set.contains(key))
    }

    fn model_port_owned(&self, _port: u16) -> bool {
        self.model_owned
    }

    fn process_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        self.processes.get(&pid).cloned()
    }

    fn try_process_identity(&self, pid: u32) -> Result<Option<ProcessIdentity>, &'static str> {
        if self.failed_probe { Err("Process check failed.") } else { Ok(self.process_identity(pid)) }
    }

    fn wsl_docker(&self) -> bool {
        self.wsl_docker
    }

    fn agent_inventory(&self) -> Vec<AgentEntry> {
        if self.panic_on_agents {
            panic!("inventory failed");
        }
        self.agents.clone()
    }
}

fn assert_row(row: &Row, status: Status, detail: &str, fix: &str) {
    assert_eq!(row.status, status, "unexpected status for {row:?}");
    assert!(
        row.detail.contains(detail),
        "expected detail {:?} to contain {:?}",
        row.detail,
        detail
    );
    assert!(
        row.fix.contains(fix),
        "expected fix {:?} to contain {:?}",
        row.fix,
        fix
    );
}

fn assert_contract(rows: &[Row]) {
    assert!(!rows.is_empty(), "rows must not be empty");
    let mut ids = HashSet::new();
    for row in rows {
        assert!(!row.title.is_empty(), "empty title: {row:?}");
        assert!(!row.detail.is_empty(), "empty detail: {row:?}");
        if matches!(row.status, Status::Warn | Status::Fail) {
            assert!(!row.fix.is_empty(), "warn/fail row missing fix: {row:?}");
        }
        if row.status == Status::Ok {
            assert!(row.fix.is_empty(), "ok row should not have fix: {row:?}");
        }
        assert!(ids.insert(row.id.clone()), "duplicate id: {}", row.id);
    }
}

fn spawn_loopback_server<F>(handler: F) -> (u16, thread::JoinHandle<()>)
where
    F: FnOnce(TcpStream) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local addr").port();
    let handle = thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            handler(stream);
        }
    });
    (port, handle)
}

#[test]
fn test_rows_follow_the_contract() {
    let tmp = TempDir::new("eva-doc-contract");
    let mut env = FakeEnv::new(tmp.path());

    let mut expected: HashSet<String> = [
        "data-dir",
        "work-copies",
        "vault",
        "settings-file",
        "gpu",
        "agents",
        "git",
        "port-model",
        "port-firecrawl",
        "docker",
        "ssh",
        "ssh_kex",
        "proxy",
        "voice",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    for name in AGENTS {
        expected.insert(format!("cli-{}", name.to_ascii_lowercase().replace(' ', "-")));
    }

    for os in [Os::Darwin, Os::Linux, Os::Windows] {
        for active in [false, true] {
            env.os = os;
            let rows = run(&env, None, active).expect("run all");
            assert_contract(&rows);
            let mut actual: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
            assert_eq!(actual.remove("hidden-browser"), os == Os::Darwin);
            assert_eq!(actual, expected);
        }
    }

    env.everything = true;
    env.fallback = (Some(0), "tool 1.2.3".to_string());
    env.agents = vec![
        make_agent("OMP", "/usr/local/bin/omp", true, "19.1.0", ""),
        make_agent("Pi", "/home/user/.local/bin/pi", false, "", ""),
        uninstalled_agent("Claude Code"),
        uninstalled_agent("Codex"),
        uninstalled_agent("Hermes"),
        uninstalled_agent("opencode"),
        uninstalled_agent("Antigravity"),
    ];
    env.ports = HashSet::from([10532, 3002]);
    env.vault = VaultInfo {
        kind: "keyring.backends.fail.Keyring".to_string(),
        name: "Keyring".to_string(),
    };
    env.env_vars.insert(
        "HTTPS_PROXY".to_string(),
        "http://proxy.example.com:8080".to_string(),
    );

    for os in [Os::Darwin, Os::Linux, Os::Windows] {
        for active in [false, true] {
            env.os = os;
            let rows = run(&env, None, active).expect("run all populated");
            assert_contract(&rows);
            let mut actual: HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
            assert_eq!(actual.remove("hidden-browser"), os == Os::Darwin);
            assert_eq!(actual, expected);
        }
    }
}

#[test]
fn test_data_dir_states() {
    let tmp = TempDir::new("eva-doc-datadir");
    let mut env = FakeEnv::new(tmp.path());

    env.os = Os::Windows;
    let data_str = env.data_dir.to_string_lossy().into_owned();
    assert_row(
        &check_data_dir(&env),
        Status::Ok,
        &format!("{data_str} · 100 GiB free"),
        "",
    );
    assert_eq!(fs::read_dir(&env.data_dir).unwrap().count(), 0);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        env.os = Os::Linux;
        assert_eq!(check_data_dir(&env).status, Status::Ok);
        fs::set_permissions(&env.data_dir, fs::Permissions::from_mode(0o755)).unwrap();
        let row = check_data_dir(&env);
        assert_row(
            &row,
            Status::Warn,
            "Other accounts",
            &format!("chmod 700 \"{data_str}\""),
        );
        fs::set_permissions(&env.data_dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(fs::read_dir(&env.data_dir).unwrap().count(), 0);
    }

    env.os = Os::Windows;
    env.free_bytes = Some(2 * 1024 * 1024 * 1024);
    assert_row(
        &check_data_dir(&env),
        Status::Warn,
        "Only 2.0 GiB free",
        "Free some",
    );
    env.free_bytes = Some(100 * 1024 * 1024 * 1024);

    let synced = env
        .home_dir
        .clone()
        .unwrap()
        .join("Documents")
        .join("Eva")
        .join(".local");
    fs::create_dir_all(&synced).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&synced, fs::Permissions::from_mode(0o700)).unwrap();
    }
    env.data_dir = synced.clone();
    assert_eq!(check_data_dir(&env).status, Status::Ok);
    env.os = Os::Darwin;
    env.dir_mode_override = Some(Some(0o700));
    assert_row(
        &check_data_dir(&env),
        Status::Warn,
        "iCloud Drive",
        "EVA_HOME",
    );
    env.dir_mode_override = None;

    let blocker = tmp.path().join("blocker");
    fs::write(&blocker, b"").unwrap();
    for missing in [blocker.clone(), blocker.join("data")] {
        env.data_dir = missing;
        assert_row(
            &check_data_dir(&env),
            Status::Fail,
            "missing or not writable",
            "EVA_HOME",
        );
    }
    assert!(blocker.is_file());

    let fresh = tmp.path().join("fresh").join("data");
    env.os = Os::Windows;
    env.data_dir = fresh.clone();
    assert_eq!(check_data_dir(&env).status, Status::Ok);
    assert!(!tmp.path().join("fresh").exists(), "a check makes no data folder: an empty one looks like an Eva that was used");

    env.writable_override = Some(false);
    assert_eq!(check_data_dir(&env).status, Status::Fail);
    // Another agent started her in its sandbox: nobody should go and change a folder that is fine.
    env.kept_out = true;
    assert_row(&check_data_dir(&env), Status::Warn, "closed room (sandbox)", "outside of the sandbox");
}

#[cfg(unix)]
#[test]
fn a_folder_that_its_rights_close_is_not_taken_for_a_sandbox() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("eva-doc-rights");
    let data = tmp.path().join("eva");
    fs::create_dir(&data).unwrap();
    let env = eva_doctor::RealEnv::new().at(data.clone());
    assert!(!env.is_kept_out(&data), "she can write there");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o500)).unwrap();
    assert!(!env.is_kept_out(&data), "its rights are the reason");
    fs::set_permissions(&data, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn test_fix_commands_survive_shell_characters_in_paths() {
    assert_eq!(
        quote_path("/home/user/.local/share/eva", Os::Linux),
        "\"/home/user/.local/share/eva\""
    );
    assert_eq!(
        quote_path("/home/user/my \"$HOME\" data", Os::Linux),
        "'/home/user/my \"$HOME\" data'"
    );
    assert_eq!(
        quote_path(r"C:\Users\user\$data", Os::Windows),
        r#""C:\Users\user\$data""#
    );
    assert_eq!(
        quote_path(r#"C:\Users\user\my "data""#, Os::Windows),
        r#""C:\Users\user\my \"data\"""#
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};

        let tmp = TempDir::new("eva-doc-quote");
        let mut env = FakeEnv::new(tmp.path());
        let odd = tmp.path().join("my \"$HOME\" data");
        fs::create_dir_all(&odd).unwrap();
        fs::set_permissions(&odd, fs::Permissions::from_mode(0o755)).unwrap();
        env.data_dir = odd.clone();
        let row = check_data_dir(&env);
        assert_row(&row, Status::Warn, "Other accounts", "Run: chmod 700 ");
        let cmd = row.fix.strip_prefix("Run: ").unwrap();
        let status = Command::new("/bin/sh")
            .args(["-c", cmd])
            .stdin(Stdio::null())
            .status()
            .expect("run /bin/sh");
        assert!(status.success(), "chmod fix failed: {cmd}");
        assert_eq!(fs::metadata(&odd).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(check_data_dir(&env).status, Status::Ok);
    }
}

#[test]
fn test_vault_is_classified_without_opening() {
    let tmp = TempDir::new("eva-doc-vault");
    let mut env = FakeEnv::new(tmp.path());

    env.vault = VaultInfo {
        kind: "keyring.backends.fail.Keyring".to_string(),
        name: "Keyring label".to_string(),
    };
    assert_row(
        &check_vault(&env),
        Status::Fail,
        "keyring.backends.fail.Keyring",
        "GNOME Keyring",
    );

    env.os = Os::Windows;
    env.vault = VaultInfo {
        kind: "keyrings.alt.file.PlaintextKeyring".to_string(),
        name: "PlaintextKeyring".to_string(),
    };
    assert_row(
        &check_vault(&env),
        Status::Fail,
        "Plaintext",
        "Credential Manager",
    );

    env.os = Os::Darwin;
    env.vault = VaultInfo {
        kind: "keyring.backends.null.Keyring".to_string(),
        name: "Keyring".to_string(),
    };
    assert_row(
        &check_vault(&env),
        Status::Fail,
        ".null.",
        "login keychain",
    );

    env.vault = VaultInfo {
        kind: "keyring.backends.macOS.Keyring".to_string(),
        name: "Keyring label".to_string(),
    };
    assert_row(
        &check_vault(&env),
        Status::Ok,
        "Keyring label (not opened by this check)",
        "",
    );
}

#[test]
fn test_gpu_states() {
    let tmp = TempDir::new("eva-doc-gpu");
    let mut env = FakeEnv::new(tmp.path());

    env.found
        .insert("nvidia-smi".to_string(), "/usr/bin/nvidia-smi".to_string());
    env.set_answer(
        "nvidia-smi",
        Some(0),
        "NVIDIA GeForce RTX 4090, 560.94, 24564 MiB",
    );
    let row = check_gpu(&env);
    assert_eq!(row.status, Status::Ok);
    assert_eq!(row.detail, "NVIDIA GeForce RTX 4090, 560.94, 24564 MiB");
    assert!(env.calls().last().unwrap().contains(&"--format=csv,noheader".to_string()));

    env.set_answer("nvidia-smi", Some(0), "Tesla T4, 550.54, 15360 MiB");
    assert_row(&check_gpu(&env), Status::Ok, "NVIDIA Tesla T4", "");

    env.set_answer("nvidia-smi", Some(9), "NVIDIA-SMI has failed");
    assert_row(
        &check_gpu(&env),
        Status::Fail,
        "cannot reach",
        "NVIDIA driver",
    );

    env.set_answer("nvidia-smi", Some(0), "");
    assert_eq!(check_gpu(&env).status, Status::Fail);

    env.found.clear();
    env.existing_files
        .insert("/usr/lib/wsl/lib/nvidia-smi".to_string());
    env.set_answer("nvidia-smi", Some(0), "NVIDIA RTX 4080, 560.0, 16384 MiB");
    assert_row(&check_gpu(&env), Status::Ok, "NVIDIA RTX 4080", "");
    env.existing_files.clear();

    env.found
        .insert("vulkaninfo".to_string(), "/usr/bin/vulkaninfo".to_string());
    env.set_answer(
        "vulkaninfo",
        Some(0),
        "GPU0:\n\tdeviceName = llvmpipe (LLVM 19.1, 256 bits)",
    );
    assert_row(
        &check_gpu(&env),
        Status::Warn,
        "software Vulkan",
        "vendor's driver",
    );

    env.set_answer(
        "vulkaninfo",
        Some(0),
        "deviceName         = AMD Radeon RX 7900 XT (RADV NAVI31)\n\
         deviceName = llvmpipe (LLVM 19.1, 256 bits)",
    );
    assert_row(
        &check_gpu(&env),
        Status::Ok,
        "Vulkan device: AMD Radeon RX 7900 XT (RADV NAVI31)",
        "",
    );

    env.set_answer("vulkaninfo", None, "");
    assert_row(
        &check_gpu(&env),
        Status::Warn,
        "No GPU was detected",
        "vulkan-tools",
    );

    env.found.clear();
    assert_row(
        &check_gpu(&env),
        Status::Warn,
        "No GPU was detected",
        "GPU driver",
    );
}

#[test]
fn test_gpu_on_apple_silicon() {
    let tmp = TempDir::new("eva-doc-apple-gpu");
    let mut env = FakeEnv::new(tmp.path());
    env.os = Os::Darwin;
    env.arch = "arm64".to_string();
    env.found
        .insert("nvidia-smi".to_string(), "/usr/bin/nvidia-smi".to_string());
    env.set_answer_fn("sysctl", |argv| {
        if argv.last().copied().unwrap_or("").ends_with("brand_string") {
            (Some(0), "Apple M3 Max".to_string())
        } else {
            (Some(0), "68719476736".to_string())
        }
    });

    assert_row(
        &check_gpu(&env),
        Status::Ok,
        "Apple M3 Max with 64 GiB unified memory (Metal)",
        "",
    );
    assert!(!env.calls().iter().any(|c| c[0].contains("nvidia-smi")));

    env.set_answer("sysctl", None, "");
    assert_eq!(check_gpu(&env).detail, "Apple Silicon (Metal)");
}

#[test]
fn test_cli_rows_and_summary() {
    let tmp = TempDir::new("eva-doc-clis");
    let mut env = FakeEnv::new(tmp.path());
    env.agents = vec![
        make_agent("OMP", "/usr/local/bin/omp", true, "19.1.0", ""),
        make_agent("Pi", "/home/user/.local/bin/pi", false, "", HINT),
        uninstalled_agent("Claude Code"),
        uninstalled_agent("Codex"),
        uninstalled_agent("Hermes"),
        uninstalled_agent("opencode"),
        uninstalled_agent("Antigravity"),
    ];
    env.found
        .insert("git".to_string(), "/usr/bin/git".to_string());
    env.set_answer("git", Some(0), "git version 2.50.1");

    let rows = check_clis(&env);
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "cli-omp",
            "cli-pi",
            "cli-claude-code",
            "cli-codex",
            "cli-hermes",
            "cli-opencode",
            "cli-antigravity",
            "agents",
            "git",
        ]
    );
    let by_id: HashMap<&str, &Row> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
    assert_row(by_id["cli-omp"], Status::Ok, "19.1.0 at /usr/local/bin/omp", "");
    assert_eq!(by_id["cli-claude-code"].title, "Claude Code");
    assert_row(
        by_id["cli-pi"],
        Status::Warn,
        "outside the PATH of your terminals",
        HINT,
    );
    for id in ["cli-claude-code", "cli-codex", "cli-hermes", "cli-opencode", "cli-antigravity"] {
        assert_row(by_id[id], Status::Skip, "Not installed.", "install page");
    }
    assert_row(by_id["agents"], Status::Ok, "2 of 7 installed.", "");
    assert_row(by_id["git"], Status::Ok, "git version 2.50.1", "");

    env.agents = vec![
        make_agent("OMP", "/home/user/.local/bin/omp", false, "", ""),
        make_agent("Codex", "/usr/local/bin/codex", true, "", ""),
    ];
    let rows = check_clis(&env);
    let by_id: HashMap<&str, &Row> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
    assert_row(
        by_id["cli-omp"],
        Status::Warn,
        "/home/user/.local/bin/omp",
        "Add \"/home/user/.local/bin\" to your PATH",
    );
    assert_row(by_id["cli-codex"], Status::Ok, "version unknown at ", "");

    env.agents.clear();
    env.found.clear();
    let rows = check_clis(&env);
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["agents", "git"]);
    assert_row(&rows[0], Status::Skip, "Eva Native works without one", "To add one");
    assert!(rows[0].fix.contains("First steps → Set up OMP or Pi") && !rows[0].fix.contains("eva setup"));
    assert_row(&rows[1], Status::Warn, "Git was not found.", "Install Git");

    env.agents = AGENTS.iter().map(|&n| uninstalled_agent(n)).collect();
    let rows = check_clis(&env);
    for id in ["cli-omp", "cli-pi"] {
        let row = rows.iter().find(|r| r.id == id).unwrap();
        assert_row(row, Status::Skip, "Not installed.", "First steps → Set up OMP or Pi");
    }
    assert_eq!(rows[rows.len() - 2].status, Status::Skip);
}

#[test]
fn test_git_shim_is_not_started_without_developer_tools() {
    let tmp = TempDir::new("eva-doc-git-shim");
    let mut env = FakeEnv::new(tmp.path());
    env.os = Os::Darwin;
    env.found
        .insert("git".to_string(), "/usr/bin/git".to_string());
    env.set_answer("git", Some(0), "git version 2.50.1 (Apple Git-155)");

    let rows = check_clis(&env);
    assert_row(rows.last().unwrap(), Status::Warn, "Git was not found.", "");
    assert!(!env.calls().iter().any(|c| c[0] == "/usr/bin/git"));

    env.set_answer("xcode-select", Some(0), "/Library/Developer/CommandLineTools");
    let rows = check_clis(&env);
    assert_row(rows.last().unwrap(), Status::Ok, "Apple Git-155", "");
}

#[test]
fn test_port_states() {
    let tmp = TempDir::new("eva-doc-ports");
    let mut env = FakeEnv::new(tmp.path());

    let rows = check_ports(&env);
    assert_eq!(rows[0].id, "port-model");
    assert_eq!(rows[1].id, "port-firecrawl");
    assert_row(
        &rows[0],
        Status::Ok,
        "Port 10532 is free. Run `eva serve` to start a local model server.",
        "",
    );
    assert_row(&rows[1], Status::Ok, "Port 3002 is free.", "");

    env.ports = HashSet::from([10532, 3002]);
    let rows = check_ports(&env);
    assert_row(
        &rows[0],
        Status::Warn,
        "Port 10532 is used by another program.",
        "eva endpoints http://127.0.0.1:10532",
    );
    assert!(rows[0].fix.contains("eva serve --port N"));
    assert_row(
        &rows[1],
        Status::Skip,
        "used by another program. Only Firecrawl needs it.",
        "Stop that program",
    );

    env.page = r#"{"message":"Firecrawl API"}"#.to_string();
    assert_row(&check_ports(&env)[1], Status::Ok, "running on port 3002", "");

    env.model_owned = true;
    assert_row(&check_ports(&env)[0], Status::Ok, "listening on port 10532", "");

    // Live Eva serve.json record with matching process identity.
    env.model_owned = false;
    let serve_path = env.data_dir.join("run").join("serve.json");
    env.files.insert(
        serve_path.to_string_lossy().into_owned(),
        r#"{
            "pid": 4242,
            "process_start_id": "998877",
            "process_program": "/usr/local/bin/llama-server",
            "started_at": 1700000000,
            "port": 10532,
            "model_id": "qwen2.5-coder-7b"
        }"#
        .to_string(),
    );
    env.processes.insert(
        4242,
        ProcessIdentity {
            pid: 4242,
            start_id: "998877".to_string(),
            program: "/usr/local/bin/llama-server".to_string(),
        },
    );
    let rows = check_ports(&env);
    assert_row(
        &rows[0],
        Status::Ok,
        "Eva is serving qwen2.5-coder-7b on port 10532 (since 2023-11-14 22:13:20 UTC).",
        "",
    );

    // Stale record: process is gone, port free.
    env.processes.clear();
    env.ports.remove(&10532);
    let rows = check_ports(&env);
    assert_row(
        &rows[0],
        Status::Warn,
        "stale (process 4242 is gone)",
        "eva serve stop",
    );

    // Stale record: PID was reused by another process, port taken.
    env.ports.insert(10532);
    env.processes.insert(
        4242,
        ProcessIdentity {
            pid: 4242,
            start_id: "111111".to_string(),
            program: "/usr/bin/other-app".to_string(),
        },
    );
    let rows = check_ports(&env);
    assert_row(&rows[0], Status::Warn, "stale", "eva serve stop");
    assert!(rows[0].fix.contains("eva endpoints http://127.0.0.1:10532"));
    assert!(rows[0].fix.contains("eva serve --port N"));
}

#[test]
fn an_uncertain_server_identity_never_offers_or_performs_a_repair() {
    use eva_doctor::{repair, DiskFiles, Outcome};

    let tmp = TempDir::new("eva-doc-server");
    let mut env = FakeEnv::new(tmp.path());
    env.os = Os::Windows;
    let path = env.data_dir.join("run").join("serve.json");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let record = r#"{"pid":42,"port":10532}"#;
    fs::write(&path, record).unwrap();
    env.files.insert(path.to_string_lossy().into_owned(), record.into());
    let row = |e: &FakeEnv| run(e, Some(&["ports"]), false).unwrap().remove(0);
    let shown = row(&env);
    assert!(shown.repair.is_some(), "a missing process allows repair of an older record");
    env.failed_probe = true;
    let unknown = row(&env);
    assert_eq!(unknown.status, Status::Warn);
    assert!(unknown.detail.contains("Process check failed") && unknown.repair.is_none());
    assert_eq!(repair(&env, &DiskFiles, &shown, false).outcome, Outcome::Skipped);
    env.failed_probe = false;
    // The full CLI asks about all warnings. A later successful probe must not
    // turn an unavailable check into a repair that was never offered.
    assert_eq!(repair(&env, &DiskFiles, &unknown, false).outcome, Outcome::Skipped);
    assert_eq!(fs::read_to_string(&path).unwrap(), record);
    env.processes.insert(42, ProcessIdentity { pid: 42, start_id: "10".into(), program: "app".into() });
    assert!(row(&env).repair.is_none(), "a live PID with no saved identity is ambiguous");
    assert_eq!(repair(&env, &DiskFiles, &shown, false).outcome, Outcome::Skipped);
    assert_eq!(fs::read_to_string(&path).unwrap(), record);

    let legacy = r#"{"pid":42,"process_start_id":"10","process_program":"d?mo.exe","port":10532}"#;
    fs::write(&path, legacy).unwrap();
    env.files.insert(path.to_string_lossy().into_owned(), legacy.into());
    env.processes.get_mut(&42).unwrap().program = "démo.exe".into();
    assert!(row(&env).repair.is_none(), "a different path spelling is not proof of PID reuse");
    assert_eq!(repair(&env, &DiskFiles, &shown, false).outcome, Outcome::Skipped);
    assert_eq!(fs::read_to_string(&path).unwrap(), legacy);
    env.processes.get_mut(&42).unwrap().start_id = "20".into();
    assert!(row(&env).repair.is_some(), "a different birth confirms reuse");
}

#[test]
fn test_docker_states() {
    let tmp = TempDir::new("eva-doc-docker");
    let mut env = FakeEnv::new(tmp.path());

    assert_row(&check_docker(&env), Status::Skip, "Not installed", "");

    env.wsl_docker = true;
    assert_row(&check_docker(&env), Status::Ok, "WSL distribution", "");
    env.wsl_docker = false;

    env.found
        .insert("docker".to_string(), "/usr/bin/docker".to_string());
    env.set_answer_fn("docker", |argv| {
        if argv.get(1) == Some(&"info") {
            (Some(0), "27.0.1".to_string())
        } else {
            (Some(0), "Docker Compose version v2.29.0".to_string())
        }
    });
    assert_row(
        &check_docker(&env),
        Status::Ok,
        "Docker and Compose v2 answer.",
        "",
    );

    env.set_answer_fn("docker", |argv| {
        if argv.get(1) == Some(&"info") {
            (Some(0), "27.0.1".to_string())
        } else {
            (Some(1), "unknown command: compose".to_string())
        }
    });
    assert_row(
        &check_docker(&env),
        Status::Skip,
        "Only Firecrawl and the sandbox need it",
        "Docker Compose v2 is missing",
    );

    env.set_answer(
        "docker",
        Some(1),
        "permission denied while trying to connect to the Docker daemon socket",
    );
    assert_row(
        &check_docker(&env),
        Status::Skip,
        "Only Firecrawl and the sandbox need it",
        "usermod -aG docker",
    );

    env.set_answer("docker", Some(1), "Cannot connect to the Docker daemon");
    assert_row(
        &check_docker(&env),
        Status::Skip,
        "Only Firecrawl and the sandbox need it",
        "Start Docker, then check again",
    );
}

#[test]
fn test_ssh_and_proxy() {
    let tmp = TempDir::new("eva-doc-ssh-proxy");
    let mut env = FakeEnv::new(tmp.path());

    assert_row(
        &check_ssh(&env),
        Status::Warn,
        "ssh was not found",
        "openssh-client",
    );
    env.os = Os::Windows;
    assert_row(
        &check_ssh(&env),
        Status::Warn,
        "ssh was not found",
        "OpenSSH Client",
    );
    env.os = Os::Darwin;
    env.found
        .insert("ssh".to_string(), "/usr/bin/ssh".to_string());
    assert_row(
        &check_ssh(&env),
        Status::Warn,
        "ssh-keygen",
        "xcode-select",
    );
    env.found
        .insert("ssh-keygen".to_string(), "/usr/bin/ssh-keygen".to_string());
    env.set_answer("ssh", Some(0), "OpenSSH_10.0p2, LibreSSL 3.3.6");
    assert_row(&check_ssh(&env), Status::Ok, "OpenSSH_10.0p2", "");
    assert_eq!(
        env.calls().last().unwrap(),
        &vec!["/usr/bin/ssh".to_string(), "-V".to_string()]
    );
    env.set_answer("ssh", None, "");
    assert_row(&check_ssh(&env), Status::Ok, "ssh is available.", "");

    assert_row(&check_proxy(&env), Status::Ok, "No proxy is configured.", "");
    env.env_vars.insert(
        "HTTP_PROXY".to_string(),
        "http://proxy.example.com:8080".to_string(),
    );
    assert_row(&check_proxy(&env), Status::Warn, "not excluded", "NO_PROXY");
    env.env_vars
        .insert("NO_PROXY".to_string(), "localhost".to_string());
    assert_eq!(check_proxy(&env).status, Status::Warn);
    env.env_vars
        .insert("NO_PROXY".to_string(), "127.0.0.1,localhost".to_string());
    assert_row(&check_proxy(&env), Status::Ok, "bypass the proxy", "");
    env.env_vars.insert("NO_PROXY".to_string(), "*".to_string());
    assert_eq!(check_proxy(&env).status, Status::Ok);
    env.env_vars.remove("HTTP_PROXY");
    env.env_vars.remove("NO_PROXY");
    env.env_vars.insert(
        "all_proxy".to_string(),
        "socks5://proxy.example.com:1080".to_string(),
    );
    assert_eq!(check_proxy(&env).status, Status::Warn);
}

#[test]
fn test_ssh_kex_states() {
    let tmp = TempDir::new("eva-doc-ssh-kex");
    let mut env = FakeEnv::new(tmp.path());

    // Missing ssh -> warn, no commands run.
    let row = check_ssh_kex(&env);
    assert_eq!(row.id, "ssh_kex");
    assert_row(&row, Status::Warn, "ssh was not found", "Update OpenSSH");
    assert!(env.calls().is_empty());

    // ML-KEM hybrid present -> ok, only `-Q kex` and `-V` are run.
    env.found
        .insert("ssh".to_string(), "/usr/bin/ssh".to_string());
    env.set_answer_fn("ssh", |argv| {
        if argv == ["/usr/bin/ssh", "-Q", "kex"] {
            (
                Some(0),
                "curve25519-sha256\nmlkem768x25519-sha256\nsntrup761x25519-sha512\n".to_string(),
            )
        } else if argv == ["/usr/bin/ssh", "-V"] {
            (Some(0), "OpenSSH_9.9p1, OpenSSL 3.2.2".to_string())
        } else {
            panic!("unexpected ssh invocation: {argv:?}");
        }
    });
    let row = check_ssh_kex(&env);
    assert_row(
        &row,
        Status::Ok,
        "mlkem768x25519-sha256",
        "",
    );
    assert!(row.detail.contains("OpenSSH_9.9p1"));
    assert_eq!(
        env.calls(),
        vec![
            vec!["/usr/bin/ssh".to_string(), "-Q".to_string(), "kex".to_string()],
            vec!["/usr/bin/ssh".to_string(), "-V".to_string()],
        ]
    );

    // Only sntrup761x25519-sha512 present -> ok.
    env.set_answer_fn("ssh", |argv| {
        if argv == ["/usr/bin/ssh", "-Q", "kex"] {
            (Some(0), "curve25519-sha256\nsntrup761x25519-sha512\n".to_string())
        } else {
            (Some(0), "OpenSSH_9.6p1, OpenSSL 3.0.13".to_string())
        }
    });
    assert_row(
        &check_ssh_kex(&env),
        Status::Ok,
        "sntrup761x25519-sha512",
        "",
    );

    // Legacy kex only -> warn with plain update OpenSSH fix.
    env.set_answer_fn("ssh", |argv| {
        if argv == ["/usr/bin/ssh", "-Q", "kex"] {
            (
                Some(0),
                "curve25519-sha256\ndiffie-hellman-group14-sha256\n".to_string(),
            )
        } else {
            (Some(0), "OpenSSH_8.4p1".to_string())
        }
    });
    let row = check_ssh_kex(&env);
    assert_row(
        &row,
        Status::Warn,
        "does not offer a post-quantum hybrid key exchange",
        "Update OpenSSH",
    );
    assert!(row.detail.contains("OpenSSH_8.4p1"));
    assert_contract(&[row]);

    // `ssh -Q kex` fails -> warn.
    env.set_answer("ssh", Some(1), "");
    assert_row(
        &check_ssh_kex(&env),
        Status::Warn,
        "does not offer a post-quantum hybrid key exchange",
        "Update OpenSSH",
    );
}

#[test]
fn test_crashing_check_becomes_warn() {
    let tmp = TempDir::new("eva-doc-panic");
    let mut env = FakeEnv::new(tmp.path());
    env.panic_on_agents = true;

    let rows = run(&env, Some(&["clis", "proxy"]), false).expect("run");
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, vec!["clis", "proxy"]);
    assert_row(
        &rows[0],
        Status::Warn,
        "could not run (panic: inventory failed)",
        "Doctor output",
    );
    assert_eq!(rows[1].status, Status::Ok);
    assert_contract(&rows);
}

#[test]
fn work_copies_are_counted_and_large_ones_get_a_next_step() {
    let tmp = TempDir::new("eva-doc-copies");
    let mut env = FakeEnv::new(tmp.path());
    let row = |env: &FakeEnv| run(env, Some(&["work-copies"]), false).unwrap().remove(0);
    assert_eq!(row(&env).detail, "No Work session left a separate project copy.");

    env.copies = FolderTotal { folders: 1, bytes: 40_000_000, complete: true };
    assert_eq!(row(&env).status, Status::Ok);
    assert!(row(&env).detail.starts_with("1 copy using 40 MB in "));

    env.copies = FolderTotal { folders: 7, bytes: 12_300_000_000, complete: false };
    assert_eq!(row(&env).status, Status::Warn);
    assert!(row(&env).detail.starts_with("7 copies using more than 12.3 GB in "));
    assert!(row(&env).fix.contains("choose Work copies"));

    // The real computer: folders are added up, a loose file and a link are not followed.
    let real = tmp.path().join("real");
    fs::create_dir_all(real.join("one/deep")).unwrap();
    fs::create_dir_all(real.join("two")).unwrap();
    fs::write(real.join("one/deep/a"), [0u8; 3000]).unwrap();
    fs::write(real.join("two/b"), [0u8; 500]).unwrap();
    fs::write(real.join("loose"), [0u8; 9000]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(real.join("one"), real.join("link")).unwrap();
    let total = RealEnv::new().folder_total(&real);
    assert_eq!(total, FolderTotal { folders: 2, bytes: 3500, complete: true });
    assert_eq!(RealEnv::new().folder_total(&real.join("missing")).folders, 0);
}

#[test]
fn test_unknown_id_and_json_output() {
    let tmp = TempDir::new("eva-doc-unknown");
    let env = FakeEnv::new(tmp.path());

    let err = run(&env, Some(&["proxy", "nope"]), false).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("Unknown check: nope. Choose from: data-dir, work-copies, hidden-browser, vault"),
        "unexpected error: {msg}"
    );

    assert_eq!(run(&env, Some(&[]), false).unwrap(), Vec::<Row>::new());

    // Selection preserves CHECKS order even when requested out of order.
    let rows = run(&env, Some(&["proxy", "data-dir"]), false).unwrap();
    assert_eq!(rows[0].id, "data-dir");
    assert_eq!(rows[1].id, "proxy");

    let json = to_json(&rows).unwrap();
    let parsed: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.len(), 2);
    for item in &parsed {
        let obj = item.as_object().unwrap();
        let keys: HashSet<&str> = obj.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            HashSet::from(["id", "title", "status", "detail", "fix"])
        );
    }
    assert_contract(&rows);
}

#[test]
fn test_counts_and_render() {
    let rows = vec![
        Row::ok("a", "Alpha", "Fine."),
        Row::new("b", "Beta", Status::Warn, "Hm.", "Do this."),
        Row::new("c", "Gamma", Status::Skip, "Not needed on this system.", ""),
    ];
    assert_eq!(
        counts(&rows),
        Counts {
            ok: 1,
            warn: 1,
            fail: 0,
            skip: 1,
        }
    );
    let rendered = render(&rows);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(
        lines,
        vec![
            "ok    Alpha                Fine.",
            "warn  Beta                 Hm.",
            "      fix: Do this.",
            "skip  Gamma                Not needed on this system.",
            "",
            "1 ok, 1 warnings, 0 failed, 1 skipped",
        ]
    );
}

#[test]
fn test_small_helpers() {
    assert_eq!(first_line("\n\n  one \ntwo"), "one");
    assert_eq!(first_line(""), "");

    let tmp = TempDir::new("eva-doc-helpers");
    let note = tmp.path().join("note");
    fs::write(&note, b" 1\n").unwrap();
    let real = RealEnv::new();
    assert_eq!(real.read_file(&note).as_deref(), Some("1"));
    assert_eq!(real.read_file(&tmp.path().join("missing")), None);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(real.listening(port));
    drop(listener);

    // Re-check against a fresh ephemeral port (retrying if a concurrent test grabs it
    // between drop and probe) so parallel test execution never causes a false positive.
    let mut saw_closed = false;
    for _ in 0..10 {
        let probe_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = probe_listener.local_addr().unwrap().port();
        drop(probe_listener);
        if !real.listening(closed_port) {
            saw_closed = true;
            break;
        }
    }
    assert!(saw_closed, "expected RealEnv::listening to report false for a closed port");
}

#[test]
fn test_local_text_reads_a_page_directly() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);
    let (port, handle) = spawn_loopback_server(move |mut peer| {
        let mut buf = [0u8; 4096];
        let n = peer.read(&mut buf).unwrap_or(0);
        seen_clone.lock().unwrap().extend_from_slice(&buf[..n]);
        let _ = peer.write_all(
            b"HTTP/1.0 200 OK\r\nContent-Length: 27\r\n\r\n{\"message\":\"Firecrawl API\"}",
        );
    });

    let body = local_text_with_timeout(port, "/", Duration::from_secs(2));
    handle.join().unwrap();
    assert_eq!(body, r#"{"message":"Firecrawl API"}"#);
    assert!(seen.lock().unwrap().starts_with(b"GET / HTTP/1.1"));
}

#[test]
fn test_local_text_does_not_follow_a_redirect() {
    let hits = Arc::new(Mutex::new(0usize));
    let target_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let target_port = target_listener.local_addr().unwrap().port();
    target_listener.set_nonblocking(true).unwrap();

    for status in [
        "301 Moved Permanently",
        "302 Found",
        "307 Temporary Redirect",
    ] {
        let status = status.to_string();
        let (port, handle) = spawn_loopback_server(move |mut peer| {
            let mut buf = [0u8; 1024];
            let _ = peer.read(&mut buf);
            let resp = format!(
                "HTTP/1.0 {status}\r\nLocation: http://127.0.0.1:{target_port}/\r\nContent-Length: 0\r\n\r\n"
            );
            let _ = peer.write_all(resp.as_bytes());
        });
        let body = local_text_with_timeout(port, "/", Duration::from_secs(2));
        handle.join().unwrap();
        assert_eq!(body, "");
    }

    if target_listener.accept().is_ok() {
        *hits.lock().unwrap() += 1;
    }
    assert_eq!(*hits.lock().unwrap(), 0);
}

#[test]
fn test_local_text_survives_a_listener_that_is_not_http() {
    let (port, handle) = spawn_loopback_server(|mut peer| {
        let mut buf = [0u8; 1024];
        let _ = peer.read(&mut buf);
        let _ = peer.write_all(b"SSH-2.0-OpenSSH_9.9\r\n");
    });
    assert_eq!(
        local_text_with_timeout(port, "/", Duration::from_secs(2)),
        ""
    );
    handle.join().unwrap();

    let (port, handle) = spawn_loopback_server(|mut peer| {
        let mut buf = [0u8; 1024];
        let _ = peer.read(&mut buf);
        let _ = peer.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n");
    });
    assert_eq!(
        local_text_with_timeout(port, "/", Duration::from_secs(2)),
        ""
    );
    handle.join().unwrap();
}

#[test]
fn test_local_text_stops_reading_a_stream_that_never_ends() {
    let (port, handle) = spawn_loopback_server(|mut peer| {
        let mut buf = [0u8; 1024];
        let _ = peer.read(&mut buf);
        let _ = peer.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
        for _ in 0..40 {
            if peer.write_all(b": Firecrawl ping\n").is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    let began = Instant::now();
    let text = local_text_with_timeout(port, "/", Duration::from_millis(300));
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(
        text.starts_with(": Firecrawl ping"),
        "unexpected prefix: {text:?}"
    );
    let _ = handle.join();

    let (port, handle) = spawn_loopback_server(|mut peer| {
        let mut buf = [0u8; 1024];
        let _ = peer.read(&mut buf);
        let _ = peer.write_all(b"HTTP/1.0 200 OK\r\n\r\nFirecrawl");
        thread::sleep(Duration::from_millis(800));
    });
    let began = Instant::now();
    let text = local_text_with_timeout(port, "/", Duration::from_millis(200));
    assert_eq!(text, "Firecrawl");
    assert!(began.elapsed() < Duration::from_millis(900));
    let _ = handle.join();
}

fn assert_no_desktop_menu_words(rows: &[Row]) {
    for row in rows {
        assert!(
            !row.fix.contains(" > "),
            "row {:?} fix contains menu breadcrumb ' > ': {:?}",
            row.id,
            row.fix
        );
        let words: Vec<String> = row
            .fix
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| w.to_ascii_lowercase())
            .collect();
        for forbidden in ["advanced", "tab", "button"] {
            assert!(
                !words.iter().any(|w| w == forbidden),
                "row {:?} fix contains forbidden word {:?}: {:?}",
                row.id,
                forbidden,
                row.fix
            );
        }
    }
}

#[test]
fn test_fix_texts_never_mention_desktop_menus() {
    let tmp = TempDir::new("eva-doc-fix-lint");
    let mut all_rows: Vec<Row> = Vec::new();

    for os in [Os::Linux, Os::Darwin, Os::Windows] {
        // 1. Default run with failing/warning/skipped rows across all checks.
        let mut env = FakeEnv::new(tmp.path());
        env.os = os;
        env.vault = VaultInfo {
            kind: "keyring.backends.fail.Keyring".to_string(),
            name: "Keyring".to_string(),
        };
        env.ports = HashSet::from([10532, 3002]);
        env.env_vars.insert(
            "HTTPS_PROXY".to_string(),
            "http://proxy.example.com:8080".to_string(),
        );
        all_rows.extend(run(&env, None, false).expect("run default failing"));

        // 2. Data folder variants: unwritable, loose dir perms, loose token perms, iCloud, low space.
        env.writable_override = Some(false);
        all_rows.push(check_data_dir(&env));
        env.writable_override = None;

        env.dir_mode_override = Some(Some(0o40755));
        all_rows.push(check_data_dir(&env));
        env.dir_mode_override = Some(Some(0o40700));
        env.file_mode_override = Some(Some(0o100644));
        all_rows.push(check_data_dir(&env));
        env.file_mode_override = Some(None);

        env.data_dir = env.home_dir.clone().unwrap().join("Documents").join("eva");
        fs::create_dir_all(&env.data_dir).unwrap();
        all_rows.push(check_data_dir(&env));

        env.data_dir = tmp.path().join("data");
        env.free_bytes = Some(1024);
        all_rows.push(check_data_dir(&env));
        env.free_bytes = Some(100 * 1024 * 1024 * 1024);

        // 3. GPU variants: nvidia-smi failure, software vulkan.
        env.found
            .insert("nvidia-smi".to_string(), "/usr/bin/nvidia-smi".to_string());
        env.set_answer("nvidia-smi", Some(9), "failed");
        all_rows.push(check_gpu(&env));
        env.found.remove("nvidia-smi");

        env.found
            .insert("vulkaninfo".to_string(), "/usr/bin/vulkaninfo".to_string());
        env.set_answer(
            "vulkaninfo",
            Some(0),
            "deviceName = llvmpipe (LLVM 19.1, 256 bits)",
        );
        all_rows.push(check_gpu(&env));
        env.found.remove("vulkaninfo");

        // 4. CLIs: outside PATH + uninstalled + unknown vendor name.
        env.agents = vec![
            make_agent("OMP", "/home/user/.local/bin/omp", false, "", ""),
            uninstalled_agent("CustomAgent"),
        ];
        all_rows.extend(check_clis(&env));

        // 5. Docker variants: missing Compose v2, permission denied, daemon stopped.
        env.found
            .insert("docker".to_string(), "/usr/bin/docker".to_string());
        env.set_answer_fn("docker", |argv| {
            if argv.get(1) == Some(&"info") {
                (Some(0), "27.0.1".to_string())
            } else {
                (Some(1), "unknown command: compose".to_string())
            }
        });
        all_rows.push(check_docker(&env));

        env.set_answer("docker", Some(1), "permission denied");
        all_rows.push(check_docker(&env));

        env.set_answer("docker", Some(1), "Cannot connect to the Docker daemon");
        all_rows.push(check_docker(&env));

        // 6. SSH variants: ssh present without ssh-keygen, legacy kex.
        env.found
            .insert("ssh".to_string(), "/usr/bin/ssh".to_string());
        all_rows.push(check_ssh(&env));
        env.set_answer("ssh", Some(0), "curve25519-sha256\n");
        all_rows.push(check_ssh_kex(&env));

        // 7. Panic catch-all row.
        env.panic_on_agents = true;
        all_rows.extend(run(&env, Some(&["clis"]), false).expect("run panic"));
    }

    assert!(!all_rows.is_empty());
    assert_no_desktop_menu_words(&all_rows);
}

#[test]
fn test_token_file_permissions_checked_without_reading() {
    let tmp = TempDir::new("eva-doc-token-perms");
    let mut env = FakeEnv::new(tmp.path());
    let token_path = env.data_dir.join("secrets.env");
    let token_str = token_path.to_string_lossy().into_owned();
    let sentinel = "EVA_TOKEN=fake-sentinel-do-not-read";
    fs::write(&token_path, sentinel).unwrap();

    // Fake file_mode override: group/world readable -> warn with chmod 600, never read.
    env.os = Os::Linux;
    env.dir_mode_override = Some(Some(0o40700));
    env.file_mode_override = Some(Some(0o100644));
    let row = check_data_dir(&env);
    assert_row(
        &row,
        Status::Warn,
        &token_str,
        &format!("Run: chmod 600 {}", quote_path(&token_str, Os::Linux)),
    );
    assert!(!row.detail.contains(sentinel));
    assert!(!row.fix.contains(sentinel));
    assert!(env.read_calls.borrow().is_empty(), "token file must never be read");

    // Fake file_mode override: owner-only -> ok.
    env.file_mode_override = Some(Some(0o100600));
    assert_eq!(check_data_dir(&env).status, Status::Ok);
    assert!(env.read_calls.borrow().is_empty());

    // Windows skips Unix chmod check.
    env.os = Os::Windows;
    env.file_mode_override = Some(Some(0o100644));
    assert_eq!(check_data_dir(&env).status, Status::Ok);

    // Real Unix metadata and shell-quoting check.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::process::{Command, Stdio};

        env.os = Os::Linux;
        env.dir_mode_override = None;
        env.file_mode_override = None;

        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o640)).unwrap();
        let row = check_data_dir(&env);
        assert_row(
            &row,
            Status::Warn,
            "sign-in token file",
            &format!("Run: chmod 600 \"{token_str}\""),
        );
        assert!(env.read_calls.borrow().is_empty());

        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(check_data_dir(&env).status, Status::Ok);

        fs::remove_file(&token_path).unwrap();
        assert_eq!(check_data_dir(&env).status, Status::Ok);

        // Path with shell metacharacters: chmod 600 fix executes cleanly.
        let odd = tmp.path().join("my \"$HOME\" token dir");
        fs::create_dir_all(&odd).unwrap();
        fs::set_permissions(&odd, fs::Permissions::from_mode(0o700)).unwrap();
        let odd_token = odd.join("secrets.env");
        fs::write(&odd_token, sentinel).unwrap();
        fs::set_permissions(&odd_token, fs::Permissions::from_mode(0o644)).unwrap();

        env.data_dir = odd;
        let row = check_data_dir(&env);
        assert_row(&row, Status::Warn, "sign-in token file", "Run: chmod 600 ");
        let cmd = row.fix.strip_prefix("Run: ").unwrap();
        let status = Command::new("/bin/sh")
            .args(["-c", cmd])
            .stdin(Stdio::null())
            .status()
            .expect("run /bin/sh");
        assert!(status.success(), "chmod 600 fix failed: {cmd}");
        assert_eq!(
            fs::metadata(&odd_token).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(check_data_dir(&env).status, Status::Ok);
        assert!(env.read_calls.borrow().is_empty());
    }
}

#[test]
fn test_google_signin_states_and_never_leaks_token() {
    let tmp = TempDir::new("eva-doc-google-signin");
    let mut env = FakeEnv::new(tmp.path());

    // 1. Missing gcloud and no saved ADC file -> Fail
    assert_eq!(probe_google_signin(&env), GoogleSignInState::MissingGcloudNoFile);
    let row = check_google_signin(&env);
    assert_row(
        &row,
        Status::Fail,
        "gcloud is not installed and no saved Google sign-in file was found",
        "--no-launch-browser",
    );

    // 2. Missing gcloud with saved ADC file -> Warn (never reads file)
    let adc_path = env
        .home_dir
        .clone()
        .unwrap()
        .join(".config")
        .join("gcloud")
        .join("application_default_credentials.json");
    env.existing_files
        .insert(adc_path.to_string_lossy().into_owned());
    assert_eq!(probe_google_signin(&env), GoogleSignInState::MissingGcloudWithFile);
    let row = check_google_signin(&env);
    assert_row(&row, Status::Warn, "gcloud is not installed", "Install Google's gcloud CLI");
    assert!(env.read_calls.borrow().is_empty(), "ADC file must never be read");
    env.existing_files.clear();

    // 3. Working -> Ok, resolved gcloud path invoked, planted token never appears
    let sentinel = "ya29.fake-unit-test-token-do-not-print";
    env.found
        .insert("gcloud".to_string(), "/custom/bin/gcloud".to_string());
    env.discard_outcome = Some(CommandOutcome::Exited {
        code: 0,
        stderr: String::new(),
    });
    assert_eq!(probe_google_signin(&env), GoogleSignInState::Working);
    let row = check_google_signin(&env);
    assert_row(&row, Status::Ok, "Working.", "");
    assert!(!row.detail.contains(sentinel));
    assert!(!row.fix.contains(sentinel));
    assert_eq!(
        env.calls().last().unwrap()[0],
        "/custom/bin/gcloud",
        "must invoke resolved gcloud path from which()"
    );

    // 4. Sign-in has run out -> Warn with both login forms
    env.discard_outcome = Some(CommandOutcome::Exited {
        code: 1,
        stderr: "ERROR: (gcloud.auth.application-default.print-access-token) Reauthentication is needed. invalid_grant".to_string(),
    });
    assert_eq!(probe_google_signin(&env), GoogleSignInState::RunOut);
    let row = check_google_signin(&env);
    assert_row(
        &row,
        Status::Warn,
        "Google sign-in has run out.",
        "Sign in again: gcloud auth application-default login",
    );
    assert!(row.fix.contains("--no-launch-browser"));

    // 5. No sign-in saved -> Warn
    env.discard_outcome = Some(CommandOutcome::Exited {
        code: 1,
        stderr: "ERROR: Could not automatically determine credentials.".to_string(),
    });
    assert_eq!(probe_google_signin(&env), GoogleSignInState::NotSaved);
    let row = check_google_signin(&env);
    assert_row(
        &row,
        Status::Warn,
        "No Google sign-in is saved",
        "gcloud auth application-default login",
    );
    assert!(row.fix.contains("--no-launch-browser"));

    // 6. Timed out -> Warn
    env.discard_outcome = Some(CommandOutcome::TimedOut);
    assert_eq!(probe_google_signin(&env), GoogleSignInState::TimedOut);
    let row = check_google_signin(&env);
    assert_row(&row, Status::Warn, "Timed out after 10 seconds", "print-access-token");
}

#[test]
fn test_lane_key_checks_present_and_absent_without_leaking_value() {
    let tmp = TempDir::new("eva-doc-lane-keys");
    let mut env = FakeEnv::new(tmp.path());
    let sentinel = "sk-fake-secret-value-never-print-98765";

    let env_spec = LaneKeySpec {
        lane_id: "hosted-primary".to_string(),
        label: "Hosted API".to_string(),
        source: LaneKeySource::EnvVar("DEMO_API_KEY".to_string()),
    };
    let absent = check_lane_key(&env, &env_spec);
    assert_row(&absent, Status::Warn, "DEMO_API_KEY is not set", "DEMO_API_KEY");

    env.env_vars
        .insert("DEMO_API_KEY".to_string(), sentinel.to_string());
    let present = check_lane_key(&env, &env_spec);
    assert_row(&present, Status::Ok, "Key is set in DEMO_API_KEY.", "");
    assert!(!present.detail.contains(sentinel));
    assert!(!present.fix.contains(sentinel));

    // Also works from secrets.env when not in process env.
    env.env_vars.clear();
    let secrets_path = env.data_dir.join("secrets.env");
    env.files.insert(
        secrets_path.to_string_lossy().into_owned(),
        format!("DEMO_API_KEY={sentinel}\n"),
    );
    let from_file = check_lane_key(&env, &env_spec);
    assert_row(&from_file, Status::Ok, "Key is set in DEMO_API_KEY.", "");
    assert!(!from_file.detail.contains(sentinel));

    // Vault key checks: unavailable, absent, present.
    let vault_spec = LaneKeySpec {
        lane_id: "vault-lane".to_string(),
        label: "Vault API".to_string(),
        source: LaneKeySource::Vault("hosted-api-key".to_string()),
    };
    assert_row(
        &check_lane_key(&env, &vault_spec),
        Status::Warn,
        "Could not check the credential vault",
        "unlocked",
    );

    env.vault_secrets = Some(HashSet::new());
    assert_row(
        &check_lane_key(&env, &vault_spec),
        Status::Warn,
        "missing from the credential vault",
        "hosted-api-key",
    );

    env.vault_secrets = Some(HashSet::from(["hosted-api-key".to_string()]));
    assert_row(
        &check_lane_key(&env, &vault_spec),
        Status::Ok,
        "in the credential vault",
        "",
    );
}

#[test]
fn test_lane_key_file_and_credentials_file_settings_and_permissions() {
    let tmp = TempDir::new("eva-doc-keyfile");
    let mut env = FakeEnv::new(tmp.path());
    let key_secret = "made-up-doctor-key-secret-778899";
    let sa_email = "demo-sa@demo-proj.iam.gserviceaccount.com";

    // settings-file recognizes api_key_file and credentials_file without requiring project_id.
    let settings = tmp.path().join("data").join("eva.toml");
    fs::write(
        &settings,
        "[[lanes]]\nid = \"g-key\"\nkind = \"vertex\"\nmodel = \"gemini-4-neon\"\napi_key_file = \"~/vertex.key\"\n\n\
         [[lanes]]\nid = \"g-sa\"\nkind = \"vertex\"\nmodel = \"gemini-4-neon\"\ncredentials_file = \"~/sa.json\"\n",
    )
    .unwrap();
    let settings_rows = run(&env, Some(&["settings-file"]), false).unwrap();
    assert_eq!(settings_rows.len(), 1);
    assert_eq!(settings_rows[0].status, Status::Ok, "{:?}", settings_rows[0]);

    // Unix open-mode warning via HostEnv::file_mode (no secret leaked).
    let key_path = env.home_dir.clone().unwrap().join("vertex.key");
    env.files.insert(key_path.to_string_lossy().into_owned(), format!("{key_secret}\n"));
    env.file_mode_override = Some(Some(0o644));
    let key_spec = LaneKeySpec {
        lane_id: "g-key".into(),
        label: "Gemini".into(),
        source: LaneKeySource::KeyFile("~/vertex.key".into()),
    };
    let key_path_str = key_path.to_string_lossy().into_owned();
    assert!(!format!("{key_spec:?}").contains("vertex.key"));
    let open_row = check_lane_key(&env, &key_spec);
    assert_eq!(open_row.status, Status::Warn, "{open_row:?}");
    assert!(
        open_row.detail.contains("0644")
            && !open_row.detail.contains(key_secret)
            && !open_row.detail.contains("vertex.key")
            && !open_row.detail.contains(&key_path_str)
            && !open_row.fix.contains("vertex.key")
    );

    env.file_mode_override = Some(Some(0o600));
    let ok_row = check_lane_key(&env, &key_spec);
    assert_eq!(ok_row.status, Status::Ok, "{ok_row:?}");
    assert!(!ok_row.detail.contains(key_secret) && !ok_row.detail.contains("vertex.key"));

    // Windows ACL warning via HostEnv::run("icacls") handles (D)(R) and ignores (DENY)(R).
    env.os = Os::Windows;
    env.found.insert("gcloud".into(), "C:\\gcloud\\gcloud.cmd".into());
    let sa_path = env.home_dir.clone().unwrap().join("sa.json");
    let sa_path_str = sa_path.to_string_lossy().into_owned();
    env.files.insert(
        sa_path_str.clone(),
        format!(r#"{{"type":"service_account","project_id":"demo-proj","client_email":"{sa_email}","token_uri":"https://oauth2.googleapis.com/token"}}"#),
    );
    let sa_spec = LaneKeySpec {
        lane_id: "g-sa".into(),
        label: "Gemini SA".into(),
        source: LaneKeySource::CredentialsFile("~/sa.json".into()),
    };
    assert!(!format!("{sa_spec:?}").contains("sa.json"));
    env.set_answer("icacls", Some(0), "C:\\keys\\sa.json Everyone:(D)(R)\n");
    let win_warn = check_lane_key(&env, &sa_spec);
    assert_eq!(win_warn.status, Status::Warn, "{win_warn:?}");
    assert!(
        win_warn.detail.contains("Windows rights")
            && !win_warn.detail.contains(sa_email)
            && !win_warn.detail.contains("demo-proj")
            && !win_warn.detail.contains("sa.json")
            && !win_warn.detail.contains(&sa_path_str)
    );

    env.set_answer("icacls", Some(0), "C:\\keys\\sa.json Everyone:(DENY)(R)\n DESKTOP\\myusers:(F)\n");
    let win_ok = check_lane_key(&env, &sa_spec);
    assert_eq!(win_ok.status, Status::Ok, "{win_ok:?}");
    assert!(!win_ok.detail.contains(sa_email) && !win_ok.detail.contains("demo-proj") && !win_ok.detail.contains("sa.json"));

    // Legacy official Google token endpoint is accepted; non-Google token_uri is rejected without leaking URL/metadata/path.
    env.files.insert(
        sa_path_str.clone(),
        r#"{"type":"service_account","project_id":"demo-proj","token_uri":"https://accounts.google.com/o/oauth2/token"}"#.into(),
    );
    assert_eq!(check_lane_key(&env, &sa_spec).status, Status::Ok);
    for bad_uri in [
        r#""https://example.com/token""#,
        r#""http://oauth2.googleapis.com/token""#,
        r#""https://oauth2.googleapis.com.example.com/token""#,
        r#""""#,
        "null",
    ] {
        env.files.insert(
            sa_path_str.clone(),
            format!(r#"{{"type":"service_account","project_id":"demo-proj","client_email":"{sa_email}","token_uri":{bad_uri}}}"#),
        );
        let bad_row = check_lane_key(&env, &sa_spec);
        assert_eq!(bad_row.status, Status::Warn, "{bad_row:?}");
        assert!(bad_row.detail.contains("token endpoint"), "{bad_row:?}");
        for forbidden in ["example.com", "oauth2.googleapis.com", "demo-proj", sa_email, "sa.json", sa_path_str.as_str()] {
            assert!(!bad_row.detail.contains(forbidden) && !bad_row.fix.contains(forbidden), "leaked {forbidden}: {bad_row:?}");
        }
    }
    env.files.insert(
        sa_path_str.clone(),
        format!(r#"{{"type":"service_account","project_id":"demo-proj","client_email":"{sa_email}","token_uri":"https://oauth2.googleapis.com/token"}}"#),
    );

    // Empty, oversized, missing-gcloud, and control-char paths warn cleanly without leaking.
    env.files.insert(key_path_str.clone(), "   \n".into());
    let empty_row = check_lane_key(&env, &key_spec);
    assert_eq!(empty_row.status, Status::Warn);
    assert!(!empty_row.detail.contains("vertex.key") && !empty_row.fix.contains("vertex.key"));
    env.files.insert(key_path_str.clone(), "x".repeat(64 * 1024 + 1));
    let big_row = check_lane_key(&env, &key_spec);
    assert!(big_row.detail.contains("too large") && !big_row.detail.contains("vertex.key"));
    let bad_path_spec = LaneKeySpec {
        lane_id: "g-bad".into(),
        label: "Gemini".into(),
        source: LaneKeySource::KeyFile("a\nb.key".into()),
    };
    let bad_path_row = check_lane_key(&env, &bad_path_spec);
    assert_eq!(bad_path_row.status, Status::Warn);
    assert!(!bad_path_row.detail.contains("b.key") && !bad_path_row.fix.contains("b.key"));
    env.found.clear();
    let no_gcloud = check_lane_key(&env, &sa_spec);
    assert_eq!(no_gcloud.status, Status::Warn);
    assert!(no_gcloud.detail.contains("gcloud is not installed") && !no_gcloud.detail.contains("sa.json"));

    // Expired personal sign-in offers valid GOOGLE_APPLICATION_CREDENTIALS without leaking path/secrets/project_id.
    let mut offer_env = FakeEnv::new(tmp.path());
    offer_env.found.insert("gcloud".into(), "/usr/bin/gcloud".into());
    offer_env.discard_outcome = Some(CommandOutcome::Exited {
        code: 1,
        stderr: "ERROR: Reauthentication is needed. invalid_grant".into(),
    });
    let env_sa = offer_env.home_dir.clone().unwrap().join("env-sa.json");
    let env_sa_str = env_sa.to_string_lossy().into_owned();
    offer_env.env_vars.insert("GOOGLE_APPLICATION_CREDENTIALS".into(), env_sa_str.clone());
    offer_env.files.insert(
        env_sa_str.clone(),
        format!(r#"{{"type":"service_account","project_id":"demo-secret-proj","client_email":"{sa_email}","token_uri":"https://oauth2.googleapis.com/token"}}"#),
    );
    let offered = check_google_signin(&offer_env);
    assert_eq!(offered.status, Status::Warn);
    assert!(offered.detail.contains("has run out") && offered.detail.contains("GOOGLE_APPLICATION_CREDENTIALS"));
    assert!(offered.fix.contains("--credentials-file"));
    for forbidden in [sa_email, "demo-secret-proj", env_sa_str.as_str(), "env-sa.json"] {
        assert!(!offered.detail.contains(forbidden), "detail leaked {forbidden}: {}", offered.detail);
        assert!(!offered.fix.contains(forbidden), "fix leaked {forbidden}: {}", offered.fix);
    }

    // Invalid/empty/non-SA/non-Google-endpoint GOOGLE_APPLICATION_CREDENTIALS does not trigger the SA offer.
    for bad in [
        "",
        r#"{"type":"authorized_user","token_uri":"https://oauth2.googleapis.com/token"}"#,
        r#"{"type":"service_account","token_uri":"https://example.com/token"}"#,
        r#"{"type":"service_account","token_uri":"http://oauth2.googleapis.com/token"}"#,
        "not-json",
    ] {
        offer_env.files.insert(env_sa_str.clone(), bad.into());
        let row = check_google_signin(&offer_env);
        assert!(row.fix.contains("gcloud auth application-default login"), "{row:?}");
        assert!(!row.fix.contains("--credentials-file") && !row.detail.contains("example.com"), "{row:?}");
    }

    // RealEnv::read_file refuses non-files and oversized files (>1 MiB).
    let real = RealEnv::new();
    let big = tmp.path().join("huge.key");
    fs::write(&big, vec![b'x'; 1024 * 1024 + 32]).unwrap();
    assert!(real.read_file(&big).is_none());
    assert!(real.read_file(tmp.path()).is_none());
    #[cfg(unix)]
    assert!(real.read_file(Path::new("/dev/null")).is_none());
}

#[cfg(unix)]
#[test]
fn test_run_command_discard_stdout_discards_stdout_and_enforces_timeout() {
    let tmp = TempDir::new("eva-doc-discard");
    let token_script = tmp.path().join("emit-token");
    let sentinel = "ya29.must-be-discarded-at-stdio-null";
    fs::write(
        &token_script,
        format!("echo \"{sentinel}\"\necho \"stderr note\" >&2\n"),
    )
    .unwrap();

    // Run through /bin/sh rather than executing the newly written file directly so a parallel
    // test's fork cannot hold the file open for writing and trigger ETXTBSY.
    let out = run_command_discard_stdout(
        &["/bin/sh", token_script.to_str().unwrap()],
        Duration::from_secs(2),
    );
    match out {
        CommandOutcome::Exited { code, stderr } => {
            assert_eq!(code, 0);
            assert_eq!(stderr, "stderr note");
            assert!(!stderr.contains(sentinel));
        }
        other => panic!("expected Exited, got {other:?}"),
    }

    let hang_script = tmp.path().join("hang-cmd");
    fs::write(&hang_script, "exec sleep 30\n").unwrap();

    let start = Instant::now();
    let timed = run_command_discard_stdout(
        &["/bin/sh", hang_script.to_str().unwrap()],
        Duration::from_millis(150),
    );
    assert_eq!(timed, CommandOutcome::TimedOut);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "timed-out subprocess took too long to terminate"
    );
}

#[test]
fn test_local_model_lane_states_and_json() {
    let tmp = TempDir::new("eva-doc-local-model");
    let mut env = FakeEnv::new(tmp.path());
    let cfg_path = env.data_dir.join("eva.toml").to_string_lossy().into_owned();

    // 1. No eva.toml / no local lane configured -> no row.
    assert!(check_local_model(&env).is_empty());
    let run_empty = run(&env, Some(&["local-model"]), false).unwrap();
    assert!(run_empty.is_empty());

    // 2. Remote non-loopback lane only -> no row.
    env.files.insert(
        cfg_path.clone(),
        r#"
[[lanes]]
id = "remote"
label = "Remote GPU"
kind = "openai"
base_url = "http://192.0.2.10:10532/v1"
model = "qwen2.5-coder-7b"
"#
        .to_string(),
    );
    assert!(check_local_model(&env).is_empty());

    // 3. Local lane configured with model, nothing answering -> Warn with `eva serve <model>`.
    env.files.insert(
        cfg_path.clone(),
        r#"
[[lanes]]
id = "local-main"
label = "Local GPU"
kind = "local"
base_url = "http://127.0.0.1:10532/v1"
model = "qwen2.5-coder-7b"
"#
        .to_string(),
    );
    let rows = run(&env, Some(&["local-model"]), false).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "local-model");
    assert_row(
        &rows[0],
        Status::Warn,
        "not answering at http://127.0.0.1:10532/v1",
        "eva serve qwen2.5-coder-7b",
    );
    assert_contract(&rows);
    // Warnings keep exit code 0 (fail count == 0).
    assert_eq!(counts(&rows).fail, 0);
    let parsed: Vec<serde_json::Value> = serde_json::from_str(&to_json(&rows).unwrap()).unwrap();
    assert_eq!(parsed[0]["id"], "local-model");
    assert_eq!(parsed[0]["status"], "warn");

    // 4. Local lane answering -> Ok listing served models.
    env.ports.insert(10532);
    env.local_pages.insert(
        (10532, "/v1/models".to_string()),
        r#"{"object":"list","data":[{"id":"qwen2.5-coder-7b"},{"id":"nomic-embed-text"}]}"#
            .to_string(),
    );
    let rows = run(&env, Some(&["local-model"]), false).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "local-model");
    assert_row(
        &rows[0],
        Status::Ok,
        "Serving qwen2.5-coder-7b, nomic-embed-text at http://127.0.0.1:10532/v1.",
        "",
    );
    assert_contract(&rows);
    let parsed: Vec<serde_json::Value> = serde_json::from_str(&to_json(&rows).unwrap()).unwrap();
    assert_eq!(parsed[0]["id"], "local-model");
    assert_eq!(parsed[0]["status"], "ok");

    // 5. Local lane without explicit model on custom port, not answering -> names `eva serve --port 11434`.
    env.ports.clear();
    env.local_pages.clear();
    env.files.insert(
        cfg_path,
        r#"
[[lanes]]
id = "local-custom"
kind = "local"
base_url = "http://localhost:11434/v1"
"#
        .to_string(),
    );
    let rows = check_local_model(&env);
    assert_eq!(rows.len(), 1);
    assert_row(&rows[0], Status::Warn, "not answering", "eva serve --port 11434");
}

#[test]
fn test_port_model_json_states_and_warn_exit_rule() {
    let tmp = TempDir::new("eva-doc-port-json");
    let mut env = FakeEnv::new(tmp.path());
    let serve_path = env.data_dir.join("run").join("serve.json").to_string_lossy().into_owned();

    // Port free
    let rows = run(&env, Some(&["ports"]), false).unwrap();
    assert_eq!(counts(&rows).fail, 0);
    let json: Vec<serde_json::Value> = serde_json::from_str(&to_json(&rows).unwrap()).unwrap();
    assert_eq!(json[0]["id"], "port-model");
    assert_eq!(json[0]["status"], "ok");

    // Port taken, no record -> Warn (fail == 0 so exit code stays 0)
    env.ports.insert(10532);
    let rows = run(&env, Some(&["ports"]), false).unwrap();
    assert_eq!(counts(&rows).fail, 0);
    assert_eq!(counts(&rows).warn, 1);
    let json: Vec<serde_json::Value> = serde_json::from_str(&to_json(&rows).unwrap()).unwrap();
    assert_eq!(json[0]["id"], "port-model");
    assert_eq!(json[0]["status"], "warn");

    // Live record -> Ok
    env.files.insert(
        serve_path.clone(),
        r#"{"pid":777,"process_start_id":"555","process_program":"/bin/llama-server","started_at":1700000000,"port":10532,"model_id":"demo-model"}"#.to_string(),
    );
    env.processes.insert(
        777,
        ProcessIdentity {
            pid: 777,
            start_id: "555".to_string(),
            program: "/bin/llama-server".to_string(),
        },
    );
    let rows = run(&env, Some(&["ports"]), false).unwrap();
    assert_eq!(counts(&rows).fail, 0);
    let json: Vec<serde_json::Value> = serde_json::from_str(&to_json(&rows).unwrap()).unwrap();
    assert_eq!(json[0]["id"], "port-model");
    assert_eq!(json[0]["status"], "ok");
    assert!(json[0]["detail"].as_str().unwrap().contains("demo-model"));

    // Stale record -> Warn (fail == 0)
    env.processes.clear();
    let rows = run(&env, Some(&["ports"]), false).unwrap();
    assert_eq!(counts(&rows).fail, 0);
    assert_eq!(counts(&rows).warn, 1);
    let json: Vec<serde_json::Value> = serde_json::from_str(&to_json(&rows).unwrap()).unwrap();
    assert_eq!(json[0]["id"], "port-model");
    assert_eq!(json[0]["status"], "warn");
    assert!(json[0]["fix"].as_str().unwrap().contains("eva serve stop"));
}

#[test]
fn test_no_legacy_product_names_in_doctor_output() {
    let tmp = TempDir::new("eva-doc-no-legacy");

    // Collect rows across every OS and failure/warning branch.
    let mut all_rows = Vec::new();
    for os in [Os::Linux, Os::Darwin, Os::Windows] {
        let mut env = FakeEnv::new(tmp.path());
        env.os = os;
        env.writable_override = Some(false);
        all_rows.push(check_data_dir(&env));

        env.writable_override = None;
        if os == Os::Darwin {
            let icloud = env.home_dir.clone().unwrap().join("Documents").join("Eva");
            fs::create_dir_all(&icloud).unwrap();
            env.data_dir = icloud;
            env.dir_mode_override = Some(Some(0o700));
            all_rows.push(check_data_dir(&env));
            env.dir_mode_override = None;
        }

        env.vault = VaultInfo {
            kind: "keyring.backends.fail.Keyring".to_string(),
            name: String::new(),
        };
        all_rows.push(check_vault(&env));

        env.ports.insert(10532);
        all_rows.extend(check_ports(&env));

        env.wsl_docker = true;
        all_rows.push(check_docker(&env));

        env.env_vars
            .insert("HTTP_PROXY".to_string(), "http://proxy.example.com:8080".to_string());
        all_rows.push(check_proxy(&env));
    }

    let rendered = render(&all_rows);
    let json = to_json(&all_rows).unwrap();
    for haystack in [&rendered, &json] {
        assert!(
            !haystack.contains("Agent Workbench"),
            "legacy product name found in doctor output:\n{haystack}"
        );
        assert!(
            !haystack.contains("WORKBENCH_"),
            "legacy env var found in doctor output:\n{haystack}"
        );
        assert!(
            !haystack.contains("AgentWorkbench"),
            "legacy WSL distro name found in doctor output:\n{haystack}"
        );
    }
}

#[test]
fn test_settings_file_states() {
    let tmp = TempDir::new("eva-doc-settings");
    let mut env = FakeEnv::new(tmp.path());
    let cfg_path = env.data_dir.join("eva.toml");
    let cfg_key = cfg_path.to_string_lossy().into_owned();

    // 1. Absent file -> Ok
    let row_absent = check_settings_file(&env);
    assert_row(&row_absent, Status::Ok, "No settings file found", "");

    // 2. Clean valid file -> Ok
    env.existing_files.insert(cfg_key.clone());
    env.files.insert(
        cfg_key.clone(),
        r#"
owner_name = "Alex"
chat_engine = "omp"
chat_mode = "freeform"

[freehand]
enabled = true
bin = "freehand"
model = "demo-9b"
effort = "high"
provider = "openai-chat"
api_base = "http://127.0.0.1:10532/v1"
local_lane = "local"
enable_thinking = true
context_window = 32768
switch_on_limit = false

[terminal]
enabled = true
max_sessions = 2
idle_timeout_secs = 900
shell = "sh"
default_cwd = "~/demo-repo"
allowed_cwd_roots = ["~/demo-repo"]

[[lanes]]
id = "local"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:10532/v1"
model = "demo-9b"

[[lanes]]
id = "backup"
kind = "vertex"
enabled = false
"#
        .to_string(),
    );
    let row_ok = check_settings_file(&env);
    assert_row(&row_ok, Status::Ok, "parsed with no unknown keys", "");

    // 3a. Unknown keys (with and without near match) -> Warn
    env.files.insert(
        cfg_key.clone(),
        "owner_nam = \"Alex\"\ncompletely_gone_key = 1\n".to_string(),
    );
    let row_unknown = check_settings_file(&env);
    assert_row(&row_unknown, Status::Warn, "owner_nam (nearest: owner_name)", "Review eva.toml");
    assert!(row_unknown.detail.contains("completely_gone_key"));

    env.files.insert(
        cfg_key.clone(),
        "chat_mod = 'chat'\n[freehand]\nenable_thinkng = true\n[terminal]\nmax_session = 2\n".to_string(),
    );
    let row_typos = check_settings_file(&env);
    assert_row(&row_typos, Status::Warn, "chat_mod (nearest: chat_mode)", "Review eva.toml");
    assert!(row_typos.detail.contains("freehand.enable_thinkng (nearest: enable_thinking)"));
    assert!(row_typos.detail.contains("terminal.max_session (nearest: max_sessions)"));

    // 3a2. The keys a fresh `eva setup` writes are known; a misspelt key inside them is not.
    env.files.insert(
        cfg_key.clone(),
        "live_lookup_words = []\n\n[router]\ncli_timeout_grace_secs = 0\n\n[evidence_gate]\njudges = 1\ntimeout_secs = 60\nsmall_checks = false\n"
            .to_string(),
    );
    let row_setup_keys = check_settings_file(&env);
    assert_row(&row_setup_keys, Status::Ok, "parsed with no unknown keys", "");
    env.files.insert(
        cfg_key.clone(),
        "[evidence_gate]\njudgez = 2\n".to_string(),
    );
    let row_gate_typo = check_settings_file(&env);
    assert_row(&row_gate_typo, Status::Warn, "evidence_gate.judgez (nearest: judges)", "Review eva.toml");

    // 3b. Lanes off without owner switching them off -> Warn
    env.files.insert(
        cfg_key.clone(),
        r#"
[[lanes]]
id = "cloud"
kind = "vertex"
enabled = true
project_id = ""
"#
        .to_string(),
    );
    let row_off = check_settings_file(&env);
    assert_row(&row_off, Status::Warn, "cloud (no project id)", "Review eva.toml");

    // 3c. A ChatGPT plan needs nothing but its kind.
    env.files.insert(cfg_key.clone(), "[[lanes]]\nid = \"chatgpt\"\nkind = \"codex\"\n".to_string());
    assert_row(&check_settings_file(&env), Status::Ok, "parsed with no unknown keys", "");

    // 4. Unparseable file -> Fail with path, line, column, reason in one sentence
    env.files.insert(
        cfg_key.clone(),
        "owner_name = \"Alex\"\n[server\nbind = \"127.0.0.1:4310\"\n".to_string(),
    );
    let row_fail = check_settings_file(&env);
    assert_row(&row_fail, Status::Fail, &cfg_key, "Fix the mistake");
    assert!(row_fail.detail.contains("line 2"), "detail: {}", row_fail.detail);
    assert!(row_fail.detail.contains("column "), "detail: {}", row_fail.detail);
    assert!(!row_fail.detail.contains('\n'), "detail: {}", row_fail.detail);
}

#[test]
fn test_sign_in_token_states() {
    let tmp = TempDir::new("eva-doc-sign-in-token");
    let mut env = FakeEnv::new(tmp.path());

    // 1. Daemon not listening -> no row.
    assert!(check_sign_in_token(&env).is_empty());
    assert!(run(&env, Some(&["sign-in-token"]), false).unwrap().is_empty());

    // 2. Daemon listening on default port 4310 with token set -> Ok.
    env.ports.insert(4310);
    env.local_pages.insert(
        (4310, "/api/health".to_string()),
        r#"{"service":"eva-d","bearer_auth_enforced":true,"status":"ok"}"#.to_string(),
    );
    let rows_ok = run(&env, Some(&["sign-in-token"]), false).unwrap();
    assert_eq!(rows_ok.len(), 1);
    assert_eq!(rows_ok[0].id, "sign-in-token");
    assert_eq!(rows_ok[0].title, "Sign-in token");
    assert_row(&rows_ok[0], Status::Ok, "port 4310", "");
    assert_contract(&rows_ok);

    // 3. Daemon listening without token -> Fail with the exact plain refusal sentence.
    env.local_pages.insert(
        (4310, "/api/health".to_string()),
        r#"{"service":"eva-d","bearer_auth_enforced":false,"sign_in":"not set up","status":"ok"}"#.to_string(),
    );
    let rows_fail = run(&env, Some(&["sign-in-token"]), false).unwrap();
    assert_eq!(rows_fail.len(), 1);
    assert_eq!(rows_fail[0].id, "sign-in-token");
    assert_eq!(rows_fail[0].title, "Sign-in token");
    assert_eq!(rows_fail[0].status, Status::Fail);
    assert_eq!(rows_fail[0].detail, NO_SIGN_IN_TOKEN_MSG);
    assert!(rows_fail[0].fix.contains("eva setup"));
    assert_contract(&rows_fail);

    // 4. Custom [server] bind port in eva.toml is honoured.
    let cfg_path = env.data_dir.join("eva.toml");
    let cfg_key = cfg_path.to_string_lossy().into_owned();
    env.existing_files.insert(cfg_key.clone());
    env.files.insert(
        cfg_key,
        "[server]\nbind = \"127.0.0.1:4499\"\n".to_string(),
    );
    env.ports.clear();
    env.ports.insert(4499);
    env.local_pages.insert(
        (4499, "/api/health".to_string()),
        r#"{"service":"eva-d","bearer_auth_enforced":true,"status":"ok"}"#.to_string(),
    );
    let rows_custom = check_sign_in_token(&env);
    assert_eq!(rows_custom.len(), 1);
    assert_row(&rows_custom[0], Status::Ok, "port 4499", "");
}

#[test]
fn test_strip_verbatim_prefix_and_path() {
    assert_eq!(
        strip_verbatim_prefix(r"\\?\C:\Users\user\eva-data"),
        r"C:\Users\user\eva-data"
    );
    assert_eq!(
        strip_verbatim_prefix(r"\\?\UNC\fileserver\share\eva-data"),
        r"\\fileserver\share\eva-data"
    );
    assert_eq!(
        strip_verbatim_prefix("/home/user/.local/share/eva"),
        "/home/user/.local/share/eva"
    );
    assert_eq!(
        strip_verbatim_prefix(r"C:\Users\user\eva-data"),
        r"C:\Users\user\eva-data"
    );
    assert_eq!(
        strip_verbatim_path(PathBuf::from(r"\\?\C:\Users\user\eva-data")),
        PathBuf::from(r"C:\Users\user\eva-data")
    );
    assert_eq!(
        strip_verbatim_path(PathBuf::from(r"\\?\UNC\fileserver\share\eva-data")),
        PathBuf::from(r"\\fileserver\share\eva-data")
    );
    assert_eq!(
        strip_verbatim_path(PathBuf::from("/home/user/.local/share/eva")),
        PathBuf::from("/home/user/.local/share/eva")
    );
}

/// Notes which process would be ended, and takes it from the list.
struct Ends(std::rc::Rc<RefCell<String>>, RefCell<Vec<u32>>);

impl eva_doctor::RepairFiles for Ends {
    fn set_mode(&self, _: &Path, _: u32) -> Result<(), String> {
        unreachable!()
    }
    fn keep_copy(&self, _: &Path, _: &str) -> Result<PathBuf, String> {
        unreachable!()
    }
    fn move_aside(&self, _: &Path, _: &str) -> Result<PathBuf, String> {
        unreachable!()
    }
    fn replace(&self, _: &Path, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn end(&self, pid: u32) -> Result<(), String> {
        self.1.borrow_mut().push(pid);
        let left: Vec<_> = self.0.borrow().lines().filter(|l| !l.starts_with(&format!("{pid} "))).map(String::from).collect();
        self.0.replace(left.join("\n"));
        Ok(())
    }
}

#[test]
fn a_hidden_copy_of_the_persons_browser_is_named_and_ends_only_after_their_yes() {
    let tmp = TempDir::new("eva-doctor-hidden-browser");
    let mut env = FakeEnv::new(tmp.path());
    let list = std::rc::Rc::new(RefCell::new(String::new()));
    let shown = list.clone();
    env.set_answer_fn("env", move |argv| {
        assert!(argv.contains(&"-xwwo"), "only the person's own processes: {argv:?}");
        (Some(0), shown.borrow().clone())
    });
    let row = |env: &FakeEnv| run(env, Some(&["hidden-browser"]), false).unwrap();
    assert!(row(&env).is_empty(), "only macOS counts a program without a window as open");
    env.os = Os::Darwin;
    assert_eq!(row(&env)[0].status, Status::Ok);

    let chrome = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    let window = format!("30 1 Wed Dec 23 01:29:02 2026 {chrome}\n");
    let tool = "20 1 Wed Dec 23 01:29:02 2026 /usr/bin/demo-tool serve\n";
    let hidden = |pid: u32| format!("{pid} 20 Wed Dec 23 01:30:00 2026 {chrome} --headless=new --user-data-dir=/tmp/demo about:blank\n");
    list.replace(format!("{window}{tool}{}", hidden(40)));
    let found = row(&env).remove(0);
    assert_eq!(found.status, Status::Warn);
    assert!(found.detail.contains("Google Chrome runs without a window, started by demo-tool."), "{}", found.detail);
    let plan = found.repair.clone().unwrap();
    assert!(plan.contains("process 40") && plan.contains("demo-tool"), "{plan}");
    let files = Ends(list.clone(), RefCell::default());
    assert_eq!(eva_doctor::repair(&env, &files, &found, true).outcome, eva_doctor::Outcome::Planned);
    // Another copy came in its place while the person read, so their yes does not count for it.
    list.replace(format!("{window}{tool}{}", hidden(41)));
    assert_eq!(eva_doctor::repair(&env, &files, &found, false).outcome, eva_doctor::Outcome::Skipped);
    assert!(files.1.borrow().is_empty());
    let done = eva_doctor::repair(&env, &files, &row(&env)[0], false);
    assert_eq!((done.outcome, files.1.borrow().as_slice()), (eva_doctor::Outcome::Repaired, &[41][..]), "{done:?}");
    assert_eq!(list.borrow().lines().count(), 2, "the window and the tool stay");

    // The person's own profile is in use there: Eva says so and offers nothing.
    list.replace(format!("{window}{tool}40 20 Wed Dec 23 01:30:00 2026 {chrome} --headless\n"));
    let own = row(&env).remove(0);
    assert_eq!((own.status, own.repair.as_ref()), (Status::Warn, None));
    assert!(own.fix.contains("process 40"), "{}", own.fix);
    assert_eq!(eva_doctor::repair(&env, &files, &own, false).outcome, eva_doctor::Outcome::Skipped);
}

#[test]
fn test_voice_names_the_engine_and_never_warns() {
    let tmp = TempDir::new("eva-doc-voice");
    let mut env = FakeEnv::new(tmp.path());
    let row = |env: &FakeEnv| run(env, Some(&["voice"]), false).unwrap().remove(0);
    let nothing = row(&env);
    assert_eq!(nothing.status, Status::Skip);
    assert!(nothing.fix.contains("eva voice setup"), "{nothing:?}");

    // The engine for English is enough for somebody who speaks nothing else.
    let speech = env.data_dir.join("speech");
    // Each part by itself, so that Windows writes the path as Eva does.
    let file = |name: &str| name.split('/').fold(speech.clone(), |folder, part| folder.join(part)).to_string_lossy().into_owned();
    env.existing_files.insert(file("cohere-transcribe-2.0-Q5_K_M.gguf"));
    assert_eq!(row(&env).status, Status::Skip, "without its library");
    env.existing_files.insert(file("transcribe-native-0.6.0-macos-arm64-metal/libtranscribe.dylib"));
    assert!(row(&env).status == Status::Ok && row(&env).detail.starts_with("Eva writes down English on this computer"), "{:?}", row(&env));

    // whisper-cli with a model is enough, and Eva's own server is better.
    env.existing_files.insert(file("ggml-base.bin"));
    env.found.insert("whisper-cli".into(), "/usr/bin/whisper-cli".into());
    assert!(row(&env).status == Status::Ok && row(&env).detail.contains("when you stop") && row(&env).detail.contains("English goes to cohere"), "{:?}", row(&env));
    env.existing_files.insert(file("engine/whisper-server"));
    env.existing_files.insert(file("ggml-large-v3-turbo-q5_0.bin"));
    assert!(row(&env).detail.contains("turbo") && row(&env).detail.contains("a few seconds"), "{:?}", row(&env));

    // The server of the settings comes first when it answers.
    env.files.insert(env.data_dir.join("eva.toml").to_string_lossy().into_owned(), "[recordings]\nspeech_url = \"http://127.0.0.1:4555/\"\n".into());
    assert!(row(&env).detail.contains("turbo"));
    env.ports.insert(4555);
    env.local_pages.insert((4555, "/health".into()), r#"{"status":"ok"}"#.into());
    assert!(row(&env).detail.contains("http://127.0.0.1:4555/ writes down"), "{:?}", row(&env));
    env.files.insert(env.data_dir.join("eva.toml").to_string_lossy().into_owned(), "[recordings]\nspeech_url = \"http://192.0.2.10:4330\"\n".into());
    assert!(row(&env).status == Status::Skip && row(&env).detail.contains("another computer"));
}

#[test]
fn broken_agent_cli_version_check_is_not_ok() {
    struct DefaultInventoryEnv<'a>(&'a FakeEnv);

    impl HostEnv for DefaultInventoryEnv<'_> {
        fn os(&self) -> Os { self.0.os() }
        fn arch(&self) -> &str { self.0.arch() }
        fn run(&self, argv: &[&str], timeout: Duration) -> (Option<i32>, String) { self.0.run(argv, timeout) }
        fn which(&self, name: &str) -> Option<String> { self.0.which(name) }
        fn read_file(&self, path: &Path) -> Option<String> { self.0.read_file(path) }
        fn is_file(&self, path: &Path) -> bool { self.0.is_file(path) }
        fn listening(&self, port: u16) -> bool { self.0.listening(port) }
        fn local_text(&self, port: u16, path: &str) -> String { self.0.local_text(port, path) }
        fn env_var(&self, name: &str) -> Option<String> { self.0.env_var(name) }
        fn home_dir(&self) -> Option<PathBuf> { self.0.home_dir() }
        fn data_dir(&self) -> PathBuf { self.0.data_dir() }
        fn ensure_writable(&self, dir: &Path) -> bool { self.0.ensure_writable(dir) }
        fn dir_mode(&self, dir: &Path) -> Option<u32> { self.0.dir_mode(dir) }
        fn free_bytes(&self, dir: &Path) -> Option<u64> { self.0.free_bytes(dir) }
    }

    let tmp = TempDir::new("eva-doc-broken-cli");
    let mut inner = FakeEnv::new(tmp.path());
    inner.found.insert("hermes".into(), "/usr/local/bin/hermes".into());
    inner.set_answer(
        "hermes",
        Some(1),
        "hermes: no dependency environment is committed for this install; run `hermes pm repair`\n",
    );
    inner.found.insert("opencode".into(), "/usr/local/bin/opencode".into());
    inner.set_answer("opencode", Some(0), "1.2.3\n");
    inner.found.insert("git".into(), "/usr/bin/git".into());
    inner.set_answer("git", Some(1), "git: missing runtime library\n");

    let env = DefaultInventoryEnv(&inner);
    let rows = check_clis(&env);
    let by_id: HashMap<&str, &Row> = rows.iter().map(|r| (r.id.as_str(), r)).collect();

    assert_ne!(by_id["cli-hermes"].status, Status::Ok, "{:?}", by_id["cli-hermes"]);
    assert_eq!(by_id["cli-hermes"].status, Status::Warn, "{:?}", by_id["cli-hermes"]);
    assert!(
        by_id["cli-hermes"].detail.contains("hermes pm repair"),
        "{:?}",
        by_id["cli-hermes"]
    );
    assert_row(by_id["cli-opencode"], Status::Ok, "1.2.3 at /usr/local/bin/opencode", "");
    assert_ne!(by_id["git"].status, Status::Ok, "{:?}", by_id["git"]);
}

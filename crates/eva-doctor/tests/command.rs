#![cfg(unix)]

use eva_doctor::env::{run_command, run_command_discard_stdout, CommandOutcome};
use eva_doctor::{check_google_signin, HostEnv, Os, RealEnv, Status};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const BUDGET: Duration = Duration::from_millis(200);

#[test]
fn a_large_diagnostic_must_not_look_like_a_successful_partial_check() {
    let budget = Duration::from_secs(8);
    // Exactly 1 MiB split between the two pipes is permitted. With one
    // more byte a truncated result could hide the final diagnostic.
    let output = "dd if=/dev/zero bs=1024 count=512 2>/dev/null";
    let command = format!("{output}; ({output}) >&2");
    let result = run_command(&["/bin/sh", "-c", &command], budget);
    assert_eq!(result, (Some(0), String::new()));
    let extra = format!("{command}; printf 1");
    let result = run_command(&["/bin/sh", "-c", &extra], budget);
    assert_eq!(result, (None, String::new()));
}

#[test]
fn an_exited_command_can_leave_stdout_open() {
    // The parent reports success. Its short-lived helper still holds the write end.
    let start = Instant::now();
    let result = run_command(
        &[
            "/bin/sh",
            "-c",
            "printf partial; sleep 2 2>/dev/null & exit 0",
        ],
        BUDGET,
    );
    assert_eq!(result, (None, String::new()));
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn an_exited_command_can_leave_stderr_open() {
    let start = Instant::now();
    let result = run_command_discard_stdout(
        &[
            "/bin/sh",
            "-c",
            "printf partial >&2; sleep 2 >/dev/null & exit 0",
        ],
        BUDGET,
    );
    assert_eq!(result, CommandOutcome::TimedOut);
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn killing_a_timed_out_child_does_not_wait_for_its_helper() {
    let start = Instant::now();
    let result = run_command(
        &["/bin/sh", "-c", "printf partial; sleep 2 & exec sleep 4"],
        BUDGET,
    );
    assert_eq!(result, (None, String::new()));
    assert!(start.elapsed() < Duration::from_millis(1500));
}

#[test]
fn complete_output_keeps_stream_order_and_diagnostic_limit() {
    let budget = Duration::from_secs(5);
    let command = [
        "/bin/sh",
        "-c",
        "printf 'err\\000or' >&2; printf out; exit 7",
    ];
    assert_eq!(
        run_command(&command, budget),
        (Some(7), "out\nerror".into())
    );

    // Once stderr reaches its cap, an open write end must not delay the verdict.
    let result = run_command_discard_stdout(
        &[
            "/bin/sh",
            "-c",
            "printf discarded; printf '%065536d' 0 >&2; sleep 2 & exit 7",
        ],
        Duration::from_secs(1),
    );
    assert_eq!(
        result,
        CommandOutcome::Exited {
            code: 7,
            stderr: "0".repeat(64 * 1024),
        }
    );
}

#[test]
fn bare_gcloud_probe_ignores_ambient_service_account_and_offers_it_on_expired_signin() {
    struct EnvRestore(&'static str, Option<std::ffi::OsString>);
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.1 {
                Some(v) => std::env::set_var(self.0, v),
                None => std::env::remove_var(self.0),
            }
        }
    }
    struct ProbeEnv {
        real: RealEnv,
        gcloud: String,
    }
    impl HostEnv for ProbeEnv {
        fn os(&self) -> Os { self.real.os() }
        fn arch(&self) -> &str { self.real.arch() }
        fn run(&self, argv: &[&str], timeout: Duration) -> (Option<i32>, String) { self.real.run(argv, timeout) }
        fn run_discard_stdout(&self, argv: &[&str], timeout: Duration) -> CommandOutcome { self.real.run_discard_stdout(argv, timeout) }
        fn which(&self, name: &str) -> Option<String> { (name == "gcloud").then(|| self.gcloud.clone()) }
        fn read_file(&self, path: &Path) -> Option<String> { self.real.read_file(path) }
        fn is_file(&self, path: &Path) -> bool { self.real.is_file(path) }
        fn listening(&self, port: u16) -> bool { self.real.listening(port) }
        fn local_text(&self, port: u16, path: &str) -> String { self.real.local_text(port, path) }
        fn env_var(&self, name: &str) -> Option<String> { self.real.env_var(name) }
        fn home_dir(&self) -> Option<PathBuf> { self.real.home_dir() }
        fn data_dir(&self) -> PathBuf { self.real.data_dir() }
        fn ensure_writable(&self, dir: &Path) -> bool { self.real.ensure_writable(dir) }
        fn dir_mode(&self, dir: &Path) -> Option<u32> { self.real.dir_mode(dir) }
        fn free_bytes(&self, dir: &Path) -> Option<u64> { self.real.free_bytes(dir) }
    }

    let dir = std::env::temp_dir().join(format!("eva-doc-gac-probe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let sa_secret = "sample-account-value-for-doctor-output-must-never-appear";
    let sa = dir.join("sa.json");
    fs::write(
        &sa,
        format!(r#"{{"type":"service_account","project_id":"demo-hidden-proj","private_key":"{sa_secret}"}}"#),
    )
    .unwrap();
    let fake_gcloud = dir.join("gcloud");
    fs::write(
        &fake_gcloud,
        "#!/bin/sh\nif [ -n \"$GOOGLE_APPLICATION_CREDENTIALS\" ]; then\n  echo 'ya29.sa-override-token'\n  exit 0\nfi\necho 'ERROR: Reauthentication is needed. invalid_grant' >&2\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&fake_gcloud, fs::Permissions::from_mode(0o755)).unwrap();

    let _guard = EnvRestore("GOOGLE_APPLICATION_CREDENTIALS", std::env::var_os("GOOGLE_APPLICATION_CREDENTIALS"));
    std::env::set_var("GOOGLE_APPLICATION_CREDENTIALS", &sa);

    let env = ProbeEnv {
        real: RealEnv::new(),
        gcloud: fake_gcloud.to_string_lossy().into_owned(),
    };
    let row = check_google_signin(&env);
    let _ = fs::remove_dir_all(&dir);

    let sa_str = sa.to_string_lossy();
    assert_eq!(row.status, Status::Warn, "{row:?}");
    assert!(row.detail.contains("has run out") && row.detail.contains("GOOGLE_APPLICATION_CREDENTIALS"), "{row:?}");
    assert!(row.fix.contains("--credentials-file"), "{row:?}");
    for forbidden in [sa_secret, "demo-hidden-proj", sa_str.as_ref(), "sa.json"] {
        assert!(!row.detail.contains(forbidden), "detail leaked {forbidden}: {row:?}");
        assert!(!row.fix.contains(forbidden), "fix leaked {forbidden}: {row:?}");
    }
}

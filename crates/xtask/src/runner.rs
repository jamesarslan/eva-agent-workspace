//! Subprocess boundary and command builders for cargo and git.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Fixed fallback commit timestamp (2024-01-01T00:00:00Z) used when not in a git checkout.
pub const FALLBACK_TIMESTAMP: u64 = 1_704_067_200;

/// The four cross-platform shipped Eva binaries.
pub const SHIPPED_BINS: [&str; 4] = ["eva", "eva-d", "wb", "eva-evals"];

/// Additional shipped binaries on Windows (native GUI tray service).
pub const WINDOWS_EXTRA_BINS: [&str; 1] = ["eva-tray"];

/// Additional shipped binaries on a Mac: the engine that writes English speech down.
pub const MAC_EXTRA_BINS: [&str; 1] = ["eva-ears"];

/// Return the shipped binary names for the target OS, named as in [`std::env::consts::OS`].
pub fn shipped_bins_for_os(os: &str) -> Vec<&'static str> {
    let mut bins = SHIPPED_BINS.to_vec();
    if os.eq_ignore_ascii_case("windows") {
        bins.extend_from_slice(&WINDOWS_EXTRA_BINS);
    }
    if os.eq_ignore_ascii_case("macos") {
        bins.extend_from_slice(&MAC_EXTRA_BINS);
    }
    bins
}

/// Specification of a subprocess invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
}

/// Output captured from a subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status_code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status_code == 0
    }
}

/// Abstraction over running external tools (`cargo`, `git`, `hostname`) so tests can inject fakes.
pub trait CommandRunner {
    fn run(&self, spec: &CommandSpec) -> Result<CommandOutput, String>;
}

/// Production runner backed by `std::process::Command`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealRunner;

impl CommandRunner for RealRunner {
    fn run(&self, spec: &CommandSpec) -> Result<CommandOutput, String> {
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args).current_dir(&spec.cwd);
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        let output = cmd
            .output()
            .map_err(|e| format!("failed to run `{}`: {e}", spec.program))?;
        Ok(CommandOutput {
            status_code: output.status.code().unwrap_or(1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }
}

/// Build the `CARGO_ENCODED_RUSTFLAGS` value that remaps local paths out of compiled binaries
/// and strips debug/symbol tables that could otherwise retain build paths (such as Mach-O
/// `N_OSO` entries on macOS).
///
/// Both raw and canonicalized path spellings are remapped so symlinked paths (for example
/// `/var` -> `/private/var` on macOS) are covered. Entries are separated by ASCII `0x1f`
/// as required by Cargo.
pub fn encoded_rustflags_for_remap(
    existing_encoded: Option<&str>,
    home_dir: Option<&Path>,
    workspace_root: &Path,
    cargo_home: Option<&Path>,
) -> String {
    let mut flags: Vec<String> = match existing_encoded {
        Some(existing) if !existing.is_empty() => {
            existing.split('\x1f').map(String::from).collect()
        }
        _ => Vec::new(),
    };
    let mut seen: Vec<String> = Vec::new();

    // Remap workspace root first (most specific when inside home).
    push_remap_spellings(&mut flags, &mut seen, workspace_root, "/src");

    if let Some(cargo) = cargo_home {
        if Some(cargo) != home_dir {
            push_remap_spellings(&mut flags, &mut seen, cargo, "/cargo");
        }
    }

    if let Some(home) = home_dir {
        push_remap_spellings(&mut flags, &mut seen, home, "/home/user");
    }

    flags.push("-C".to_string());
    flags.push("debuginfo=0".to_string());
    flags.push("-C".to_string());
    flags.push("strip=symbols".to_string());
    #[cfg(target_os = "macos")]
    {
        flags.push("-C".to_string());
        flags.push("split-debuginfo=off".to_string());
    }

    flags.join("\x1f")
}

fn push_remap_spellings(
    flags: &mut Vec<String>,
    seen: &mut Vec<String>,
    path: &Path,
    target: &str,
) {
    let mut candidates = Vec::with_capacity(2);
    let raw = path.to_string_lossy().into_owned();
    if !raw.is_empty() {
        candidates.push(raw);
    }
    if let Ok(canon) = std::fs::canonicalize(path) {
        let canon_str = canon.to_string_lossy().into_owned();
        if !canon_str.is_empty() && !candidates.iter().any(|c| c == &canon_str) {
            candidates.push(canon_str);
        }
    }
    for from in candidates {
        if !seen.iter().any(|s| s == &from) {
            seen.push(from.clone());
            flags.push(format!("--remap-path-prefix={from}={target}"));
        }
    }
}

/// Build the `cargo build --release` command specification for the four cross-platform shipped binaries.
pub fn build_release_command(
    workspace_root: &Path,
    home_dir: Option<&Path>,
    cargo_home: Option<&Path>,
    existing_encoded_rustflags: Option<&str>,
) -> CommandSpec {
    build_release_command_for_os(
        workspace_root,
        home_dir,
        cargo_home,
        existing_encoded_rustflags,
        "linux",
    )
}

/// Build the `cargo build --release` command specification for the target OS's shipped binaries.
pub fn build_release_command_for_os(
    workspace_root: &Path,
    home_dir: Option<&Path>,
    cargo_home: Option<&Path>,
    existing_encoded_rustflags: Option<&str>,
    os: &str,
) -> CommandSpec {
    let rustflags = encoded_rustflags_for_remap(
        existing_encoded_rustflags,
        home_dir,
        workspace_root,
        cargo_home,
    );
    let mut args = vec![
        "build".to_string(),
        "--release".to_string(),
        "--locked".to_string(),
    ];
    for bin in shipped_bins_for_os(os) {
        args.push("--bin".to_string());
        args.push(bin.to_string());
    }
    let mut env = vec![("CARGO_ENCODED_RUSTFLAGS".to_string(), rustflags)];
    if os == "windows" {
        // Rust's remapping does not reach C __FILE__ strings. aws-lc-sys applies its
        // own prefix map with the Clang driver, but skips it for cl and clang-cl.
        env.push(("AWS_LC_SYS_CC".to_string(), "clang.exe".to_string()));
    }
    CommandSpec { program: "cargo".to_string(), args, cwd: workspace_root.to_path_buf(), env }
}

/// Query git for the HEAD commit timestamp (Unix seconds), falling back to `FALLBACK_TIMESTAMP`.
pub fn git_commit_timestamp(runner: &dyn CommandRunner, workspace_root: &Path) -> u64 {
    let spec = CommandSpec {
        program: "git".to_string(),
        args: vec![
            "log".to_string(),
            "-1".to_string(),
            "--format=%ct".to_string(),
        ],
        cwd: workspace_root.to_path_buf(),
        env: Vec::new(),
    };
    match runner.run(&spec) {
        Ok(out) if out.success() => out
            .stdout
            .trim()
            .parse::<u64>()
            .unwrap_or(FALLBACK_TIMESTAMP),
        _ => FALLBACK_TIMESTAMP,
    }
}

/// Try to obtain the machine's hostname via the `hostname` command as a fallback.
pub fn hostname_via_command(runner: &dyn CommandRunner, cwd: &Path) -> Option<String> {
    let spec = CommandSpec {
        program: "hostname".to_string(),
        args: Vec::new(),
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
    };
    match runner.run(&spec) {
        Ok(out) if out.success() => {
            let name = out.stdout.trim();
            if name.is_empty() {
                None
            } else {
                Some(name.to_string())
            }
        }
        _ => None,
    }
}

//! Build the published, locked package only on an explicit installation request.
use super::{isolate, program, run, storage, Error, Progress, Step};
use crate::adapter::FIRECRAWL;
#[cfg(unix)]
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const REQUIREMENTS: &str = "Firecrawl Local needs current Rust (1.89 or newer) with Cargo and a C compiler. Check rustc --version on the Eva host, then restart Eva.";
const INSTALL_FAILED: &str = "Firecrawl Local could not be built. Check Rust, your C build tools, access to crates.io and free disk space, then try again.";
const VERIFY_FAILED: &str =
    "Firecrawl Local did not start at the expected version. Install it again from Plugins.";

fn compiler(exe: PathBuf, work: &Path) -> Command {
    let mut cmd = Command::new(exe);
    isolate(&mut cmd, work, work);
    // Existing rustup shims need the installed toolchain. Leave the user's
    // Cargo config, registry credentials and all project settings behind.
    let rustup = std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".rustup")));
    if let Some(dir) = rustup.filter(|d| d.is_absolute() && d.join("toolchains").is_dir()) {
        cmd.env("RUSTUP_HOME", dir);
    }
    cmd.env("RUSTUP_AUTO_INSTALL", "0")
        .env("RUSTUP_NO_UPDATE_CHECK", "1")
        .env("CARGO_HOME", work.join("cargo"))
        .env("CARGO_TARGET_DIR", work.join("build"))
        .env("CARGO_NET_RETRY", "2")
        // The upstream fat LTO build uses excessive memory on smaller hosts.
        .env("CARGO_PROFILE_RELEASE_LTO", "off")
        .env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "16")
        .env("CARGO_PROFILE_RELEASE_OPT_LEVEL", "1")
        .env("CARGO_PROFILE_RELEASE_DEBUG", "0")
        .env("CARGO_INCREMENTAL", "0");
    cmd
}

pub(super) fn install(dir: &Path, work: &Path, progress: &Progress) -> Result<(), Error> {
    let mut cargo = compiler(program("cargo")?, work);
    let mut rustc = compiler(program("rustc")?, work);
    program("cc")?;
    rustc.arg("--version");
    let deadline = Instant::now() + Duration::from_secs(10);
    let rust = crate::vendor_cli::read_stdout(rustc, deadline, 1024)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| Error::validation(REQUIREMENTS))?;
    if !rust
        .strip_prefix("rustc 1.")
        .and_then(|v| v.split('.').next())
        .and_then(|v| v.parse::<u32>().ok())
        .is_some_and(|v| v >= 89)
    {
        return Err(Error::validation(REQUIREMENTS));
    }
    cargo
        .args([
            "install",
            "--locked",
            "--version",
            &format!("={FIRECRAWL}"),
            "--registry",
            "crates-io",
            "--jobs",
            "2",
            "--root",
        ])
        .arg(dir)
        .arg("firecrawl-local");
    run(
        &mut cargo,
        Instant::now() + Duration::from_secs(15 * 60),
        progress,
        INSTALL_FAILED,
    )?;
    progress.step(Step::Checking);

    let binary = dir.join("bin/firecrawl-local");
    if !binary.symlink_metadata().map_err(storage)?.is_file() {
        return Err(Error::validation(VERIFY_FAILED));
    }
    // Keep this private even on systems whose default umask permits group writes.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).map_err(storage)?;
    }
    progress.step(Step::Starting);
    if !crate::firecrawl_local::version_matches(&binary, work) {
        return Err(Error::validation(VERIFY_FAILED));
    }
    Ok(())
}

#[test]
fn firecrawl_build_uses_private_cargo_and_existing_rust_only() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path();
    let cmd = compiler(PathBuf::from("cargo"), work);
    assert_eq!(cmd.get_current_dir(), Some(work));
    let env = cmd.get_envs().collect::<std::collections::BTreeMap<_, _>>();
    for (key, path) in [
        ("HOME", work.to_owned()),
        ("USERPROFILE", work.to_owned()),
        ("CARGO_HOME", work.join("cargo")),
        ("CARGO_TARGET_DIR", work.join("build")),
        ("RUSTUP_AUTO_INSTALL", PathBuf::from("0")),
    ] {
        assert_eq!(env[std::ffi::OsStr::new(key)], Some(path.as_os_str()));
    }
    for key in [
        "RUSTC_WRAPPER",
        "RUSTFLAGS",
        "CARGO_REGISTRY_TOKEN",
        "FIRECRAWL_API_KEY",
        "EVA_HOME",
    ] {
        assert!(!env.contains_key(std::ffi::OsStr::new(key)));
    }
}

//! Offline child process with a private home and temporary directory.
//! System file metadata is visible for path resolution. File contents need an allow rule.
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::Command;

const BACKEND: &str = "/usr/bin/sandbox-exec";
const PROFILE: &str = r#"(version 1)
(deny default)
(import "dyld-support.sb")
(allow process-fork process-exec)
(allow signal (target self))
(allow sysctl-read)
(allow file-read-metadata)
(allow file-read* file-map-executable (subpath "/usr/bin") (subpath "/usr/lib") (subpath "/usr/libexec")
  (subpath "/usr/share") (subpath "/System/Library") (subpath "/System/Volumes/Preboot/Cryptexes/OS/System/Library") (subpath "/System/Cryptexes/OS/System/Library") (subpath "/bin") (subpath "/sbin")
  (subpath "/Library/Developer/CommandLineTools")
  (literal "/private/var/select/sh") (literal "/private/etc/localtime") (literal "/private/etc/paths") (subpath "/private/var/db/timezone")
  (literal "/dev/null") (literal "/dev/urandom") (literal "/dev/random"))
(allow file-read* file-write* file-map-executable (subpath (param "ROOT")) (subpath (param "TEMP")))
(allow file-write-data (literal "/dev/null"))
(deny file-read* file-write* (subpath (param "GIT")) (subpath (param "EVA")))"#;

pub(super) fn available() -> bool {
    Path::new(BACKEND).is_file()
}

pub(super) fn prepare(
    root: &Path,
    cwd: &Path,
    program: &OsStr,
    args: &[String],
) -> io::Result<super::Prepared> {
    let scratch = tempfile::Builder::new().prefix("eva-command-").tempdir()?;
    let temp = scratch.path().canonicalize()?;
    let mut cmd = Command::new(BACKEND);
    cmd.env_clear()
        .env(
            "PATH",
            "/Library/Developer/CommandLineTools/usr/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        )
        .env("LANG", "en_US.UTF-8")
        .env("HOME", &temp)
        .env("TMPDIR", &temp)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .current_dir(cwd);
    for (name, path) in [
        ("ROOT=", root),
        ("TEMP=", &temp),
        ("GIT=", &root.join(".git")),
        ("EVA=", &root.join(".eva")),
    ] {
        let mut parameter = OsString::from(name);
        parameter.push(path);
        cmd.arg("-D").arg(parameter);
    }
    cmd.args(["-p", PROFILE]).arg(program).args(args);
    Ok((cmd, Some(scratch)))
}

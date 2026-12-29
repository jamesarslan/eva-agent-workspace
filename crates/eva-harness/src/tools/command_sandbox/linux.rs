//! Native commands need the project and system tools. Only the parent contacts the model.

use std::ffi::OsStr;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};
use std::process::Command;

const HOME: &str = "/tmp/eva-command-home";
const RUNTIME: &[&str] = &[
    "/bin",
    "/lib",
    "/lib64",
    "/usr/bin",
    "/usr/lib",
    "/usr/lib64",
    "/usr/share/zoneinfo",
    "/usr/share/locale",
    "/usr/share/python3",
];

enum Mask {
    Directory,
    File,
}

fn backend() -> Option<&'static Path> {
    ["/usr/bin/bwrap", "/bin/bwrap"]
        .into_iter()
        .map(Path::new)
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

pub(super) fn available() -> bool {
    backend().is_some()
}

pub(super) fn prepare(
    root: &Path,
    cwd: &Path,
    program: &OsStr,
    args: &[String],
) -> io::Result<Command> {
    let bwrap = backend().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Bubblewrap is unavailable. No command was started.",
        )
    })?;
    build(
        bwrap,
        root,
        cwd,
        program,
        args,
        |dir| dir.is_dir(),
        |path| match path.symlink_metadata() {
            Ok(meta) if meta.is_dir() => Ok(Some(Mask::Directory)),
            Ok(meta) if meta.is_file() => Ok(Some(Mask::File)),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The project metadata must not be a link or a special file.",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        },
    )
}

// The caller passes a canonical, checked workspace. No bind of /, the user's home, the
// project parent, /run or the host's temporary directory. Recreate only the parent names.
fn build(
    bwrap: &Path,
    root: &Path,
    cwd: &Path,
    program: &OsStr,
    args: &[String],
    runtime_exists: impl Fn(&Path) -> bool,
    mask_for: impl Fn(&Path) -> io::Result<Option<Mask>>,
) -> io::Result<Command> {
    let reserved = [
        "/bin", "/lib", "/lib64", "/usr", "/proc", "/dev", "/sys", "/run", "/etc", HOME,
    ];
    if !root.is_absolute()
        || !cwd.starts_with(root)
        || root == Path::new("/tmp")
        || cwd.components().any(|part| part == Component::ParentDir)
        || reserved
            .iter()
            .any(|name| root.starts_with(name) || Path::new(name).starts_with(root))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Run the command inside a project outside the system folders.",
        ));
    }

    let mut cmd = Command::new(bwrap);
    cmd.current_dir("/")
        .env_clear()
        .args([
            "--unshare-all",
            "--die-with-parent",
            "--cap-drop",
            "ALL",
            "--clearenv",
        ])
        .args([
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "HOME",
            HOME,
        ])
        .args(["--setenv", "TMPDIR", HOME, "--setenv", "LANG", "C.UTF-8"])
        // A project may itself be under /tmp. Keep the reconstructed parents on
        // the read-only root so writes beside the project fail, even in scratch.
        .args(["--dev", "/dev", "--proc", "/proc", "--tmpfs", HOME]);
    for &dir in RUNTIME {
        if runtime_exists(Path::new(dir)) {
            cmd.args(["--ro-bind", dir, dir]);
        }
    }
    cmd.arg("--bind").arg(root).arg(root);
    for name in [".git", ".eva"] {
        let path = root.join(name);
        match mask_for(&path)? {
            Some(Mask::Directory) => {
                cmd.arg("--tmpfs").arg(&path).arg("--remount-ro").arg(&path);
            }
            Some(Mask::File) => {
                cmd.args(["--ro-bind", "/dev/null"]).arg(&path);
            }
            None => (),
        }
    }
    cmd.args(["--remount-ro", "/", "--chdir"])
        .arg(cwd)
        .arg("--")
        .arg(program)
        .args(args);
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_project_is_bound_writable_and_arguments_stay_literal() {
        let root = Path::new("/tmp/example project");
        let cmd = build(
            Path::new("/usr/bin/bwrap"),
            root,
            &root.join("src"),
            OsStr::new("python3"),
            &[
                "-m".into(),
                "unittest".into(),
                "--bind".into(),
                "a b".into(),
            ],
            |dir| dir != Path::new("/lib64"),
            |dir| {
                Ok(Some(if dir.ends_with(".git") {
                    Mask::Directory
                } else {
                    Mask::File
                }))
            },
        )
        .unwrap();
        let args = cmd
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        let (options, inner) = args.split_at(args.iter().position(|arg| *arg == "--").unwrap());
        assert_eq!(inner, ["--", "python3", "-m", "unittest", "--bind", "a b"]);
        assert!(options.contains(&"--unshare-all") && options.contains(&"--die-with-parent"));
        assert!(options.contains(&"--clearenv"));
        assert!(options.windows(3).any(|w| w == ["--setenv", "HOME", HOME]));
        assert!(options
            .windows(3)
            .any(|w| w == ["--setenv", "TMPDIR", HOME]));
        assert!(options.windows(2).any(|w| w == ["--tmpfs", HOME]));
        assert!(!options.windows(2).any(|w| w == ["--tmpfs", "/tmp"]));
        assert!(options
            .windows(2)
            .any(|w| w == ["--chdir", "/tmp/example project/src"]));
        assert_eq!(options.iter().filter(|a| **a == "--bind").count(), 1);
        assert!(options
            .windows(3)
            .any(|w| w == ["--bind", "/tmp/example project", "/tmp/example project"]));
        assert!(options
            .windows(2)
            .any(|w| w == ["--remount-ro", "/tmp/example project/.git"]));
        assert!(options
            .windows(3)
            .any(|w| w == ["--ro-bind", "/dev/null", "/tmp/example project/.eva"]));
        assert!(options
            .windows(3)
            .filter(|w| w[0] == "--ro-bind")
            .all(|w| w[1] == "/dev/null" || RUNTIME.contains(&w[1])));
        assert!(!options.contains(&"/lib64"));
    }

    #[test]
    fn rejects_external_working_directories_and_system_roots() {
        for (root, cwd) in [
            ("/", "/"),
            ("/tmp", "/tmp"),
            ("/usr/bin", "/usr/bin"),
            ("/tmp/demo", "/tmp/demo-2"),
            ("/tmp/demo", "/tmp/demo/../other"),
            (HOME, HOME),
        ] {
            assert!(build(
                Path::new("/bin/bwrap"),
                Path::new(root),
                Path::new(cwd),
                OsStr::new("true"),
                &[],
                |_| true,
                |_| Ok(None)
            )
            .is_err());
        }
    }

    #[test]
    fn refuses_ambiguous_metadata_before_starting_a_command() {
        let root = Path::new("/tmp/demo");
        let result = build(
            Path::new("/bin/bwrap"),
            root,
            root,
            OsStr::new("true"),
            &[],
            |_| true,
            |_| Err(io::Error::from(io::ErrorKind::PermissionDenied)),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
}

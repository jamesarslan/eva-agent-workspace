//! Starting Codex. Tests put a made-up app server in its place.

use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// Which program answers, and with which sign-in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SignIn {
    /// The `codex` program.
    pub program: String,
    /// The folder of a Codex account that is kept apart from the usual one. `None` is the usual one.
    pub home: Option<PathBuf>,
}

/// A started program. It ends when this is dropped.
pub struct Running {
    pub input: Box<dyn Write + Send>,
    pub output: Box<dyn BufRead + Send>,
    pub end: Box<dyn Send>,
}

/// Starts the app server of a sign-in.
pub trait Starter: Send + Sync {
    fn start(&self, sign_in: &SignIn) -> io::Result<Running>;
}

/// The program on this computer.
pub(crate) struct Installed;

/// What Codex gets of Eva's environment. Keys of other services stay out of it.
const KEPT: [&str; 41] = [
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TERM", "LANG", "LC_ALL", "LC_CTYPE", "TZ", "TMP", "TEMP", "TMPDIR",
    "USERPROFILE", "APPDATA", "LOCALAPPDATA", "SYSTEMROOT", "WINDIR", "PROGRAMFILES", "PROGRAMFILES(X86)",
    "PROGRAMDATA", "PATHEXT", "COMSPEC", "HOMEDRIVE", "HOMEPATH", "USERNAME", "DBUS_SESSION_BUS_ADDRESS",
    "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "SSL_CERT_FILE",
    "SSL_CERT_DIR", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "no_proxy", "CODEX_HOME",
];

/// The file of a program on Windows. npm brings Codex as `codex.cmd`, and the system itself looks
/// only for `codex.exe`. The first folder of the path wins, as in a terminal.
fn file_of(program: &str, path: Option<&OsStr>) -> PathBuf {
    if program.contains(['/', '\\', '.']) {
        return program.into();
    }
    let folders = path.into_iter().flat_map(std::env::split_paths).filter(|folder| folder.is_absolute());
    let mut files = folders.flat_map(|folder| [".exe", ".cmd"].map(|ending| folder.join(format!("{program}{ending}"))));
    files.find(|file| file.is_file()).unwrap_or_else(|| program.into())
}

impl Starter for Installed {
    fn start(&self, sign_in: &SignIn) -> io::Result<Running> {
        let program = &sign_in.program;
        let path = std::env::var_os("PATH");
        let mut command = Command::new(if cfg!(windows) { file_of(program, path.as_deref()) } else { program.into() });
        command.env_clear().envs(KEPT.iter().filter_map(|name| Some((name, std::env::var_os(name)?))));
        if let Some(home) = &sign_in.home {
            command.env("CODEX_HOME", home);
        }
        command
            .arg("app-server")
            .current_dir(crate::conversation::folder())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Ctrl-C in a terminal stops an answer. It must not end the program that the next one needs.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other("Codex has no standard input or output"));
        };
        Ok(Running { input: Box::new(input), output: Box::new(BufReader::new(output)), end: Box::new(Ends(child)) })
    }
}

struct Ends(Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_windows_the_codex_of_npm_is_found_and_the_first_folder_wins() {
        let place = std::env::temp_dir().join(format!("eva-codex-path-{}", std::process::id()));
        let [empty, npm, own] = ["empty", "npm", "own"].map(|name| place.join(name));
        [&empty, &npm, &own].into_iter().for_each(|folder| std::fs::create_dir_all(folder).unwrap());
        // npm puts a script for other shells beside it, which Windows cannot start.
        ["codex", "codex.cmd"].iter().for_each(|file| std::fs::write(npm.join(file), "").unwrap());
        std::fs::write(own.join("codex.exe"), "").unwrap();
        let found = |folders: &[&PathBuf]| file_of("codex", Some(&std::env::join_paths(folders).unwrap()));
        assert_eq!(found(&[&empty, &npm, &own]), npm.join("codex.cmd"));
        assert_eq!(found(&[&empty, &own, &npm]), own.join("codex.exe"));
        assert_eq!((found(&[&empty]), file_of("codex", None)), ("codex".into(), "codex".into()));
        assert_eq!(file_of("/opt/codex", Some(&std::env::join_paths([&npm]).unwrap())), PathBuf::from("/opt/codex"));
        let path = std::env::join_paths([PathBuf::from("."), npm.clone()]).unwrap();
        std::fs::write(npm.join("codex.exe"), "").unwrap();
        assert_eq!(file_of("codex", Some(&path)), npm.join("codex.exe"));
        std::fs::remove_dir_all(&place).unwrap();
    }
}

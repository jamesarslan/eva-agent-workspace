//! The Eva app of this Mac: the only program that macOS lets show notifications as "Eva".
//! The background service starts it with one fixed word and hands everything else over its
//! standard input, where no other program can read it.
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The app's own program inside `Eva.app/Contents/MacOS`.
pub const PROGRAM: &str = "eva-app";

static DATA: OnceLock<PathBuf> = OnceLock::new();

/// Name the data folder of this Eva once, at the start of the program.
pub fn keeps_data_in(dir: &Path) {
    let _ = DATA.set(dir.to_path_buf());
}

pub fn data_folder() -> Option<&'static Path> {
    DATA.get().map(PathBuf::as_path)
}

fn note_path(data: &Path) -> PathBuf {
    data.join("run").join("app")
}

/// The app writes down where it is, so that a service in another folder finds it.
pub fn remember(data: &Path, program: &Path) -> io::Result<()> {
    let note = note_path(data);
    std::fs::create_dir_all(data.join("run"))?;
    std::fs::write(note, program.to_string_lossy().as_bytes())
}

/// Whether an app has opened this data folder before.
pub fn remembered(data: &Path) -> bool {
    note_path(data).is_file()
}

/// The app beside this program, the one that opened this data folder last, or the one in Applications.
pub fn find() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let beside = std::env::current_exe().ok().and_then(|exe| exe.canonicalize().ok()).map(|exe| exe.with_file_name(PROGRAM));
    let noted = data_folder().and_then(|data| std::fs::read_to_string(note_path(data)).ok()).map(|path| PathBuf::from(path.trim()));
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let placed = |folder: PathBuf| folder.join("Eva.app/Contents/MacOS").join(PROGRAM);
    let usual = [Some(placed("/Applications".into())), home.as_ref().map(|home| placed(home.join("Applications")))];
    [beside, noted].into_iter().chain(usual).flatten().find(|path| is_app(path))
}

/// The program is part of an app, and nobody but this person or the system can change it.
fn is_app(program: &Path) -> bool {
    let inside = program.is_absolute()
        && program.file_name().is_some_and(|name| name == PROGRAM)
        && program.parent().is_some_and(|dir| dir.ends_with("Contents/MacOS"))
        && program.ancestors().nth(3).is_some_and(|app| app.extension().is_some_and(|end| end == "app"));
    inside && only_mine(program)
}

#[cfg(unix)]
fn only_mine(program: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let me = std::env::var_os("HOME").and_then(|home| std::fs::metadata(home).ok()).map(|home| home.uid());
    program.symlink_metadata().is_ok_and(|file| {
        file.is_file() && (file.uid() == 0 || Some(file.uid()) == me) && file.mode() & 0o022 == 0 && file.mode() & 0o100 != 0
    })
}

#[cfg(not(unix))]
fn only_mine(_program: &Path) -> bool {
    false
}

/// What the app answered.
pub struct Answer {
    pub ok: bool,
    pub text: String,
}

/// Start the app's program with one word, give it `input` and wait for its answer.
pub fn run(program: &Path, word: &str, input: &str, wait: Duration) -> Result<Answer, String> {
    let mut command = Command::new(program);
    if let Some(data) = data_folder() {
        command.env("EVA_HOME", data);
    }
    let mut child = command
        .arg(word)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("The Eva app could not start: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let until = Instant::now() + wait;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("The Eva app did not answer.".into());
            }
        }
    };
    // The answers are one short line, so they fit into the pipe.
    let mut text = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = out.take(64 * 1024).read_to_string(&mut text);
    }
    Ok(Answer { ok: status.success(), text: text.trim().into() })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn program(dir: &Path, folder: &str, text: &str, mode: u32) -> PathBuf {
        let dir = dir.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(PROGRAM);
        // Another program writes it: while this one has it open, a test beside it can start something
        // that inherits the open file, and then "Text file busy" comes.
        let made = Command::new("/bin/sh").args(["-c", "printf %s \"$2\" > \"$1\"", "sh"]).arg(&path).arg(text).status();
        assert!(made.unwrap().success());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }

    #[test]
    fn only_the_program_of_an_app_that_others_cannot_change_counts() {
        let dir = tempfile::tempdir().unwrap();
        assert!(is_app(&program(dir.path(), "Eva.app/Contents/MacOS", "", 0o755)));
        assert!(!is_app(&program(dir.path(), "Open.app/Contents/MacOS", "", 0o775)));
        assert!(!is_app(&program(dir.path(), "bin", "", 0o755)));
        assert!(!is_app(Path::new("Eva.app/Contents/MacOS/eva-app")));
        assert!(!is_app(&dir.path().join("Gone.app/Contents/MacOS/eva-app")));
        let link = dir.path().join("Linked.app/Contents/MacOS");
        std::fs::create_dir_all(&link).unwrap();
        std::os::unix::fs::symlink("/bin/sh", link.join(PROGRAM)).unwrap();
        assert!(!is_app(&link.join(PROGRAM)));
    }

    #[test]
    fn the_words_travel_over_the_standard_input_and_a_silent_app_is_given_up() {
        let dir = tempfile::tempdir().unwrap();
        let echo = program(dir.path(), "Eva.app/Contents/MacOS", "#!/bin/sh\necho \"$#:$1\"; cat; exit 3\n", 0o755);
        let got = run(&echo, "notify", "the text", Duration::from_secs(20)).unwrap();
        assert_eq!((got.ok, got.text.as_str()), (false, "1:notify\nthe text"));
        let slow = program(dir.path(), "Slow.app/Contents/MacOS", "#!/bin/sh\nexec sleep 30\n", 0o755);
        assert!(run(&slow, "notify", "", Duration::from_millis(200)).is_err());
    }
}

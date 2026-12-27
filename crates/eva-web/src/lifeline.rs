//! A browser that ends with the program that started it, also when that program is killed.
//!
//! Chrome's debugging pipe is the lifeline: with `--remote-debugging-pipe` Chrome ends itself as
//! soon as the other end of the pipe closes, and the system closes it however its owner ended.
//! The browser leads a process group of its own, so that ending it by force reaches its helpers.
#![allow(unsafe_code)]
use std::io::{self, PipeReader, PipeWriter};
use std::process::{Child, Command};

/// Eva's ends of the pipe. The browser lives as long as they are open.
pub struct Lifeline {
    pub commands: PipeWriter,
    pub answers: PipeReader,
}

/// Start a browser whose arguments hold `--remote-debugging-pipe`.
pub fn spawn(cmd: &mut Command) -> io::Result<(Child, Lifeline)> {
    let (input, commands) = io::pipe()?;
    let (answers, output) = io::pipe()?;
    let child = connect(cmd, input, output)?;
    Ok((child, Lifeline { commands, answers }))
}

#[cfg(windows)]
fn connect(cmd: &mut Command, input: PipeReader, output: PipeWriter) -> io::Result<Child> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    let read = input.as_raw_handle();
    let write = output.as_raw_handle();
    for h in [read, write] {
        // SAFETY: both pipe handles are owned here, remain open until after
        // spawn, and are closed on return, including any error.
        if unsafe { SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    cmd.arg(format!("--remote-debugging-io-pipes={},{}", read as usize, write as usize)).spawn()
}

#[cfg(unix)]
fn connect(cmd: &mut Command, input: PipeReader, output: PipeWriter) -> io::Result<Child> {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let (read, write) = (input.as_raw_fd(), output.as_raw_fd());
    // SAFETY: both ends stay open until spawn has returned. In the forked child use
    // only async-signal-safe descriptor operations. Work above 4 so neither
    // destination can overwrite a source, even with no other open files.
    unsafe {
        cmd.process_group(0).pre_exec(move || {
            let r = libc::fcntl(read, libc::F_DUPFD_CLOEXEC, 5);
            let w = libc::fcntl(write, libc::F_DUPFD_CLOEXEC, 5);
            if r < 0 || w < 0 || libc::dup2(r, 3) < 0 || libc::dup2(w, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
}

/// Send `signal` to a program without such a pipe as soon as this one has ended, however it ended.
/// Linux watches the thread that starts the program, so that thread has to last as long as this
/// program. A program that gets other rights when it starts, like one from a snap, is not told.
#[cfg(target_os = "linux")]
pub fn tie(cmd: &mut Command, signal: libc::c_int) {
    use std::os::unix::process::CommandExt;
    let parent = std::process::id();
    // SAFETY: in the forked child these are plain system calls without memory of this program.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, signal as libc::c_ulong) != 0 {
                return Err(io::Error::last_os_error());
            }
            // This program ended in between, and nothing would tell the new one any more.
            if u32::try_from(libc::getppid()) != Ok(parent) {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/// End a running browser of [`spawn`] by force, together with its helpers.
pub fn end(child: &mut Child) {
    if matches!(child.try_wait(), Ok(Some(_))) {
        return;
    }
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        // SAFETY: the child is not waited for yet, so its number still belongs to it. Only a
        // process that leads its own group gives that group its number.
        unsafe {
            if libc::getpgid(pid) == pid {
                libc::killpg(pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::headless::{find_headless_browser, unique_browser_profile_dir};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const ROLE: &str = "EVA_TEST_LIFELINE";

    fn browser(program: &str, profile: &std::path::Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.arg(format!("--user-data-dir={}", profile.display()))
            .args(["--headless=new", "--disable-gpu", "--no-first-run", "--use-mock-keychain"])
            .args(["--remote-debugging-pipe", "--remote-debugging-port=0", "about:blank"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if cfg!(target_os = "linux") {
            cmd.arg("--no-sandbox");
        }
        cmd
    }

    /// The processes that name this folder, by their numbers.
    fn alive(folder: &std::path::Path) -> Vec<String> {
        let list = if cfg!(windows) {
            let all = "Get-CimInstance Win32_Process | % { \"$($_.ProcessId) $($_.CommandLine)\" }";
            Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", all]).output().unwrap()
        } else {
            Command::new("ps").args(["-Awwo", "pid=,command="]).output().unwrap()
        };
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        list.lines().filter(|line| line.contains(&*folder.to_string_lossy())).map(String::from).collect()
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let begun = Instant::now();
        while !done() {
            assert!(begun.elapsed() < Duration::from_secs(30), "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Not a test of its own: the program that `a_killed_program_leaves_no_browser` kills.
    #[test]
    fn a_program_with_two_browsers() {
        let Some(folder) = std::env::var_os(ROLE).map(std::path::PathBuf::from) else { return };
        let program = find_headless_browser().unwrap();
        let _browsers = ["one", "two"].map(|name| spawn(&mut browser(program, &folder.join(name))).unwrap());
        // A child that has nothing to do with them must not keep them alive.
        let (program, words): (_, &[_]) = if cfg!(windows) { ("ping", &["-n", "60", "127.0.0.1"]) } else { ("sleep", &["60"]) };
        let mut other = Command::new(program).args(words).stdout(Stdio::null()).spawn().unwrap();
        std::fs::write(folder.join("other"), other.id().to_string()).unwrap();
        let _ = other.wait();
    }

    #[test]
    fn a_killed_program_leaves_no_browser() {
        let Some(_) = find_headless_browser() else { return };
        let folder = unique_browser_profile_dir("lifeline");
        std::fs::create_dir_all(&folder).unwrap();
        let mut program = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "lifeline::tests::a_program_with_two_browsers"])
            .env(ROLE, &folder)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let port = |name: &str| folder.join(name).join("DevToolsActivePort").exists();
        until("both browsers answer", || port("one") && port("two") && folder.join("other").exists());
        assert!(alive(&folder).len() >= 2);
        // This is SIGKILL or its like on Windows, so no code of that program runs any more.
        program.kill().unwrap();
        program.wait().unwrap();
        until("no browser is left", || alive(&folder).is_empty());
        let other = std::fs::read_to_string(folder.join("other")).unwrap();
        let (end, words): (_, &[_]) = if cfg!(windows) { ("taskkill", &["/F", "/PID"]) } else { ("kill", &[]) };
        assert!(Command::new(end).args(words).arg(other).status().unwrap().success(), "the other child still ran");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Not a test of its own: the program that `a_tied_program_hears_that_the_other_one_was_killed` kills.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_with_a_tied_one() {
        let Some(folder) = std::env::var_os(TIED).map(std::path::PathBuf::from) else { return };
        // It ends by itself after a minute, in case nobody tells it.
        let script = r#"trap 'echo told > "$0/told"; exit 0' TERM; : > "$0/ready"; for i in $(seq 600); do sleep 0.1; done"#;
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]).arg(&folder).stdout(Stdio::null()).stderr(Stdio::null());
        tie(&mut cmd, libc::SIGTERM);
        let _ = cmd.spawn().unwrap().wait();
    }

    #[cfg(target_os = "linux")]
    const TIED: &str = "EVA_TEST_TIED";

    #[cfg(target_os = "linux")]
    #[test]
    fn a_tied_program_hears_that_the_other_one_was_killed() {
        let folder = unique_browser_profile_dir("tied");
        std::fs::create_dir_all(&folder).unwrap();
        let mut program = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "lifeline::tests::a_program_with_a_tied_one"])
            .env(TIED, &folder)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        until("the tied program runs", || folder.join("ready").exists());
        assert!(!folder.join("told").exists());
        program.kill().unwrap();
        program.wait().unwrap();
        until("the tied program is told", || folder.join("told").exists());
        until("the tied program ends", || alive(&folder).is_empty());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[cfg(unix)]
    #[test]
    fn ending_by_force_reaches_the_helpers() {
        let mut cmd = Command::new("/bin/sh");
        let mark = unique_browser_profile_dir("helpers");
        cmd.args(["-c", "sh -c 'while :; do sleep 0.1; done' \"$0\" & wait"]).arg(&mark);
        let (mut child, _lifeline) = spawn(&mut cmd).unwrap();
        until("the helper runs", || alive(&mark).len() >= 2);
        end(&mut child);
        until("the helper ends", || alive(&mark).is_empty());
        end(&mut child);
    }
}

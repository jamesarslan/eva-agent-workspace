//! Signing in is the owner's job. Eva opens an ordinary browser window with
//! the agent's own profile, without remote control, and closes it when they
//! are done. It never sees the password and never reads the owner's browser.
use super::{browser, ChildGuard, Home, Result};
use crate::agent_spaces::Preferences;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub(super) struct SignIns(Arc<Mutex<BTreeMap<String, Open>>>);

/// A sign-in window: its keeper and the browser it shows. The next address goes to the same
/// browser, also when another one has arrived since.
struct Open {
    keeper: ChildGuard,
    program: PathBuf,
}

impl Open {
    fn runs(&mut self) -> bool {
        matches!(self.keeper.0.try_wait(), Ok(None))
    }
}

/// Variables a desktop window needs on Linux. Nothing else is passed on.
#[cfg(target_os = "linux")]
const DISPLAY: [&str; 4] = ["DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR"];

/// How long a running browser may take to show another address.
const HAND_OVER: Duration = Duration::from_secs(8);

/// No sign-in takes longer. On a Mac a browser goes on without a window until somebody ends it.
const LONGEST: Duration = Duration::from_secs(60 * 60);

/// How often the keeper looks whether the browser still has a window, and how many looks in a row
/// must find none before it counts as closed.
const LOOK: Duration = Duration::from_millis(500);
const LOOKS: u32 = 20;

/// How long the browser may take to write its cookies. The one who waits for that waits longer.
const SAVES: Duration = Duration::from_secs(6);

/// Asks the browser to close like a person does, so that it saves its cookies first. On Linux Chrome
/// takes SIGTERM for the end of the whole desktop and can lose the cookies of the last half minute.
/// Only a page that asks before you leave it can hold the window open. The one who closes the window
/// then ends it by force.
#[cfg(unix)]
const CLOSE: libc::c_int = if cfg!(target_os = "linux") { libc::SIGHUP } else { libc::SIGTERM };

/// `eva-d sign-in-window PROGRAM ARGUMENTS…` starts the browser and ends it when its input
/// closes, so no window outlives the Eva that opened it, however she ended.
pub(crate) fn keep_window(mut command: impl Iterator<Item = OsString>) -> i32 {
    let Some(program) = command.next() else { return 2 };
    let mut start = Command::new(program);
    start.args(command).stdin(Stdio::null());
    #[cfg(target_os = "linux")]
    eva_web::lifeline::tie(&mut start, CLOSE);
    let Ok(browser) = start.spawn() else { return 1 };
    #[cfg(windows)]
    let _tie = tie(&browser);
    let (gone, told) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        let _ = gone.send(());
    });
    #[cfg(target_os = "macos")]
    let look = super::shown::has_window;
    // Elsewhere a browser ends with its last window.
    #[cfg(not(target_os = "macos"))]
    let look = |_| None;
    keep(browser, &told, LONGEST, LOOK, look)
}

/// Windows ends the browser when the last handle of this job closes, so also when this keeper is
/// killed. Only the browser itself is in it: its helpers end with it, and a program that the person
/// opens from there goes on.
#[cfg(windows)]
fn tie(browser: &Child) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects as job;
    // SAFETY: a job without a name and with the usual rights. No other program gets its handle.
    let new = unsafe { job::CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if new.is_null() {
        return None;
    }
    // SAFETY: the handle was just made and belongs to nobody else.
    let tie = unsafe { OwnedHandle::from_raw_handle(new) };
    let mut limits = job::JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | job::JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
    // SAFETY: the limits are of the kind and size that are named, and both handles stay open here.
    let done = unsafe {
        job::SetInformationJobObject(
            tie.as_raw_handle(),
            job::JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        ) != 0
            && job::AssignProcessToJobObject(tie.as_raw_handle(), browser.as_raw_handle()) != 0
    };
    done.then_some(tie)
}

/// Whether the person closed every window of the browser. That is sure only when the system named
/// one before and then none for a while. No answer of the system says nothing.
#[derive(Default)]
struct Windows {
    seen: bool,
    without: u32,
}

impl Windows {
    fn closed(&mut self, shown: Option<bool>) -> bool {
        self.seen |= shown == Some(true);
        self.without = if self.seen && shown == Some(false) { self.without + 1 } else { 0 };
        self.without >= LOOKS
    }
}

fn keep(mut browser: Child, gone: &mpsc::Receiver<()>, longest: Duration, every: Duration, look: impl Fn(u32) -> Option<bool>) -> i32 {
    let until = Instant::now() + longest;
    let (mut windows, mut next) = (Windows::default(), Instant::now());
    loop {
        if let Ok(Some(done)) = browser.try_wait() {
            return done.code().unwrap_or(0);
        }
        let told = gone.recv_timeout(every.min(Duration::from_millis(100)));
        let closed = Instant::now() >= next && {
            next = Instant::now() + every;
            windows.closed(look(browser.id()))
        };
        if told != Err(mpsc::RecvTimeoutError::Timeout) || closed || Instant::now() > until {
            close(&mut browser);
            return 0;
        }
    }
}

/// Close every window of the browser as its X does. `taskkill` without force says that it did, but
/// it can reach only a helper window of the keyboard, and the browser goes on.
#[cfg(windows)]
fn close_windows(browser: u32) {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
    unsafe extern "system" fn each(window: HWND, browser: LPARAM) -> BOOL {
        let (mut owner, mut class) = (0, [0; 32]);
        // SAFETY: Windows names a window, and both answers have room here. A window that is gone by
        // now belongs to nobody.
        unsafe {
            GetWindowThreadProcessId(window, &mut owner);
            let length = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) as usize;
            // Chrome, Edge and Chromium call their windows this.
            if owner as LPARAM == browser && String::from_utf16_lossy(&class[..length]) == "Chrome_WidgetWin_1" {
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    // SAFETY: the function above has the wanted form and is only called until this returns.
    unsafe { EnumWindows(Some(each), browser as LPARAM) };
}

/// Ask first, so that cookies reach the disk, and end a stuck browser.
fn close(browser: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(browser.id()) {
        // SAFETY: the pid belongs to a child that is not waited for yet.
        unsafe {
            libc::kill(pid, CLOSE);
        }
    }
    #[cfg(windows)]
    close_windows(browser.id());
    let until = Instant::now() + SAVES;
    while Instant::now() < until && matches!(browser.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = browser.kill();
    let _ = browser.wait();
}

/// A window of this profile that no running Eva knows, and whether somebody else already asked it
/// to close: its keeper when that is still there, and on Linux the system when it is not.
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq)]
struct Left {
    pid: libc::pid_t,
    told: bool,
}

/// Chrome notes its number in its data folder. The number may belong to another program by now, so
/// that program has to name this very folder.
#[cfg(unix)]
fn left_behind(profile: &Path) -> Option<Left> {
    let note = std::fs::read_link(profile.join("SingletonLock")).ok()?;
    let pid = note.to_str()?.rsplit('-').next()?.parse::<libc::pid_t>().ok().filter(|pid| *pid > 1)?;
    let shown = Command::new("/bin/ps").args(["-ww", "-o", "ppid=,command=", "-p", &pid.to_string()]).stdin(Stdio::null()).output().ok()?;
    let shown = String::from_utf8_lossy(&shown.stdout).into_owned();
    let (parent, command) = shown.trim_start().split_once(' ')?;
    let (_, rest) = command.split_once(&format!(" --user-data-dir={}", profile.display()))?;
    // Work without a window holds on to a pipe and ends by itself.
    let window = !command.contains(" --remote-debugging-pipe");
    (window && (rest.is_empty() || rest.starts_with([' ', '\n']))).then_some(Left { pid, told: cfg!(target_os = "linux") || parent != "1" })
}

/// End such a window, so that it neither takes the person's links nor keeps the profile. Its keeper
/// is killed too after `pkill -9 eva-d`. A window that was asked already gets time, because a second
/// word to end would cut the browser off while it saves.
#[cfg(unix)]
fn end(profile: &Path, left: Left) {
    // SAFETY: a signal to a process that was just seen to be a window of Eva.
    let tell = |signal| unsafe { libc::kill(left.pid, signal) == 0 };
    let goes = |most: Duration| {
        let until = Instant::now() + most;
        while Instant::now() < until && tell(0) {
            std::thread::sleep(Duration::from_millis(50));
        }
        left_behind(profile).is_none_or(|now| now.pid != left.pid)
    };
    if left.told && goes(SAVES + Duration::from_secs(1)) {
        return;
    }
    tell(CLOSE);
    if !goes(SAVES) {
        tell(libc::SIGKILL);
    }
}

fn profile(data: &Path, id: &str) -> PathBuf {
    data.join("agent-screens").join(id).join("browser")
}

/// Before this profile is used again.
pub(super) fn clear(data: &Path, profile_id: &str) {
    let profile = profile(data, profile_id);
    #[cfg(unix)]
    if let Some(left) = left_behind(&profile) {
        end(&profile, left);
    }
    #[cfg(not(unix))]
    let _ = profile;
}

/// The same for every agent, once when Eva starts. It looks at once, before anybody can open a new
/// window, and does not wait for their end.
pub(crate) fn clear_all(data: &Path) {
    #[cfg(unix)]
    for entry in std::fs::read_dir(data.join("agent-screens")).into_iter().flatten().flatten() {
        let profile = entry.file_name().to_str().map(|id| profile(data, id));
        if let Some((profile, left)) = profile.and_then(|profile| left_behind(&profile).map(|left| (profile, left))) {
            std::thread::spawn(move || end(&profile, left));
        }
    }
    #[cfg(not(unix))]
    let _ = data;
}

/// What the person reads first in the window, with a link to each site. It is a file in the
/// agent's own folder. `links` says whether a link that is clicked elsewhere can open there.
fn first_page(home: &Home, addresses: &[&str], links: bool) -> Result<String> {
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    let host = |url: &str| url::Url::parse(url).ok()?.host_str().map(str::to_owned);
    let link = |url: &&str| {
        let shown = host(url).unwrap_or_else(|| url.to_string());
        format!("<p><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">Open {}</a></p>", escape(url), escape(&shown))
    };
    let page = PAGE.replace("{warning}", if links { WARNING } else { "" }).replace("{links}", &addresses.iter().map(link).collect::<String>());
    let file = home.home.join("sign-in.html");
    std::fs::write(&file, page).map_err(|_| "folder")?;
    Ok(url::Url::from_file_path(&file).map_err(|()| "folder")?.into())
}

const PAGE: &str = include_str!("signin.html");
/// Only macOS sends a link to a browser because it is open.
const WARNING: &str = "<p>Until then, a link you click in another app can open here while your own browser is closed.</p>";

impl SignIns {
    /// Whether a sign-in window is still open for this agent.
    pub fn open(&self, id: &str) -> bool {
        self.shows(id).is_some()
    }
    /// The browser of the open window.
    fn shows(&self, id: &str) -> Option<PathBuf> {
        let mut map = self.0.lock().ok()?;
        map.retain(|_, open| open.runs());
        map.get(id).map(|open| open.program.clone())
    }
    /// Show these sites in the agent's sign-in window, and open it when it is not there.
    pub fn begin(&self, id: &str, p: &Preferences, data: &Path, addresses: &[&str]) -> Result<()> {
        if !p.options.machine.is_empty() {
            return Err("elsewhere");
        }
        if cfg!(target_os = "macos") && !p.options.keep_signins {
            return Err("keep");
        }
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let (mut cmd, program) = {
            let home = Home::new(data, &p.profile_id)?;
            let mut keeper = home.program(std::env::current_exe().map_err(|_| "unavailable")?);
            keeper.arg("sign-in-window");
            if let Some(program) = self.shows(id) {
                (browser::window(&home, &program, keeper, addresses), program)
            } else {
                let program = browser::for_signing_in(data).ok_or("no window")?;
                let links = cfg!(target_os = "macos") && !browser::apart(&program);
                clear(data, &p.profile_id);
                browser::closed_well(&home.profile);
                (browser::window(&home, &program, keeper, &[&first_page(&home, addresses, links)?]), program)
            }
        };
        #[cfg(target_os = "linux")]
        {
            let mut shown = false;
            for key in DISPLAY {
                if let Some(value) = std::env::var_os(key).filter(|v| !v.is_empty()) {
                    shown |= key != "XAUTHORITY" && key != "XDG_RUNTIME_DIR";
                    cmd.env(key, value);
                }
            }
            if !shown {
                return Err("window");
            }
        }
        self.show(id, &program, cmd)
    }
    fn show(&self, id: &str, program: &Path, mut cmd: Command) -> Result<()> {
        let open = |keeper| Open { keeper, program: program.to_owned() };
        let mut child = {
            let mut map = self.0.lock().map_err(|_| "busy")?;
            // A group of its own, so that ending the keeper by force ends the browser too.
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
            let child = ChildGuard(cmd.stdin(Stdio::piped()).spawn().map_err(|_| "chrome")?);
            if !map.get_mut(id).is_some_and(Open::runs) {
                map.insert(id.to_owned(), open(child));
                return Ok(());
            }
            child
        };
        // The browser is running. This second start only hands it the addresses and ends.
        let until = Instant::now() + HAND_OVER;
        while Instant::now() < until {
            match child.0.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Ok(Some(done)) if done.success() => return Ok(()),
                // The running browser did not take the addresses.
                _ => return Err("window busy"),
            }
        }
        // The first one closed in between, so this is the window now.
        let mut map = self.0.lock().map_err(|_| "busy")?;
        if map.get_mut(id).is_some_and(Open::runs) {
            return Err("window busy");
        }
        map.insert(id.to_owned(), open(child));
        Ok(())
    }
    pub fn finish(&self, id: &str) {
        let open = self.0.lock().ok().and_then(|mut map| map.remove(id));
        let Some(mut open) = open else { return };
        // The keeper hears that and closes the window.
        drop(open.keeper.0.stdin.take());
        let until = Instant::now() + SAVES + Duration::from_secs(2);
        while Instant::now() < until && open.runs() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_browser_that_eva_ended_does_not_offer_to_restore_its_pages() {
        let dir = tempfile::tempdir().unwrap();
        browser::closed_well(dir.path());
        let file = dir.path().join("Default").join("Preferences");
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{"profile":{"exit_type":"Crashed","name":"Crashed"}}"#).unwrap();
        browser::closed_well(dir.path());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), r#"{"profile":{"exit_type":"Normal","name":"Crashed"}}"#);
    }

    /// The word to close, as a script names it.
    #[cfg(unix)]
    const ASKED: &str = if cfg!(target_os = "linux") { "HUP" } else { "TERM" };

    /// Tests that run behind `nohup` ignore that word, and a script cannot change that by itself.
    #[cfg(unix)]
    fn hears(cmd: &mut Command) -> &mut Command {
        use std::os::unix::process::CommandExt;
        // SAFETY: one plain system call in the forked child.
        unsafe {
            cmd.pre_exec(|| {
                libc::signal(CLOSE, libc::SIG_DFL);
                Ok(())
            })
        }
    }

    /// Stands in for a browser with this profile. It saves its cookies when it is asked to end, and
    /// a second word to end cuts that off, as with Chrome.
    #[cfg(unix)]
    struct Fake(libc::pid_t, PathBuf);
    #[cfg(unix)]
    impl Fake {
        fn start(dir: &Path, id: &str, more: &str, then: &str) -> Self {
            let browser = r#"trap 'told=1; trap - WORD' WORD; : > "$0.ready"; while [ -z "$told" ]; do sleep 0.05; done; sleep 0.5; echo ok > "$0""#.replace("WORD", ASKED);
            let (file, profile) = (dir.join(id), profile(dir, id));
            std::fs::create_dir_all(&profile).unwrap();
            // The one who starts it ends at once, unless `then` lets it go on.
            let script = format!("sh -c \"$2\" \"$0\" \"$1\" >/dev/null 2>&1 & echo $!; while [ ! -e \"$0.ready\" ]; do sleep 0.02; done; {then}");
            let folder = format!("--user-data-dir={}{more}", profile.display());
            let mut start = Command::new("sh");
            start.args(["-c", &script]).arg(&file).args([&folder, &browser]).stdout(Stdio::piped());
            let mut start = hears(&mut start).spawn().unwrap();
            let mut line = String::new();
            std::io::BufRead::read_line(&mut std::io::BufReader::new(start.stdout.take().unwrap()), &mut line).unwrap();
            std::thread::spawn(move || start.wait());
            while !dir.join(format!("{id}.ready")).exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::os::unix::fs::symlink(format!("demo-host-{}", line.trim()), profile.join("SingletonLock")).unwrap();
            Self(line.trim().parse().unwrap(), file)
        }
        fn runs(&self) -> bool {
            unsafe { libc::kill(self.0, 0) == 0 }
        }
        fn saved(&self) -> bool {
            self.1.exists()
        }
    }
    #[cfg(unix)]
    impl Drop for Fake {
        fn drop(&mut self) {
            unsafe { libc::kill(self.0, libc::SIGKILL) };
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_window_whose_keeper_was_killed_too_ends_at_the_next_start_and_nothing_else_does() {
        let dir = tempfile::tempdir().unwrap();
        let left = Fake::start(dir.path(), "left", " file:///demo/sign-in.html", "");
        let hidden = Fake::start(dir.path(), "hidden", " --headless=new --remote-debugging-pipe about:blank", "");
        let other = Fake::start(dir.path(), "other", "-of-somebody-else", "");
        // A number that nobody has any more, and a folder without a note.
        for id in ["gone", "quiet"] {
            std::fs::create_dir_all(profile(dir.path(), id)).unwrap();
        }
        std::os::unix::fs::symlink("demo-host-999999999", profile(dir.path(), "gone").join("SingletonLock")).unwrap();
        clear_all(dir.path());
        let until = Instant::now() + Duration::from_secs(20);
        while left.runs() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!left.runs() && left.saved(), "asked first, so that it can save");
        assert!(hidden.runs() && other.runs());
    }

    /// Eva was killed and starts again at once, while the keeper still closes the window.
    #[cfg(unix)]
    #[test]
    fn a_window_that_its_keeper_closes_is_not_told_twice() {
        let dir = tempfile::tempdir().unwrap();
        let closing = Fake::start(dir.path(), "closing", "", &format!("sleep 0.3; kill -{ASKED} $!; wait $!"));
        std::thread::sleep(Duration::from_millis(400));
        clear(dir.path(), "closing");
        assert!(!closing.runs() && closing.saved(), "cut off while it saved");
    }

    #[test]
    fn a_computer_without_an_ordinary_browser_hears_what_a_sign_in_needs() {
        let words = super::super::explanation("no window");
        assert!(words.contains("Install Google Chrome") && !words.contains("small browser"), "{words}");
    }

    const KEEPER: &str = "EVA_TEST_KEEPER";

    /// The window of a browser, never shown. It saves when it is asked to close.
    #[cfg(windows)]
    fn a_window_that_saves() {
        use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        unsafe extern "system" fn hears(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            if message == WM_CLOSE {
                std::fs::write(PathBuf::from(std::env::var_os(KEEPER).unwrap()).with_extension("saved"), "ok").unwrap();
                std::process::exit(0);
            }
            // SAFETY: the words of Windows are handed on as they came.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        let name = windows_sys::core::w!("Chrome_WidgetWin_1");
        let none = std::ptr::null_mut();
        // SAFETY: names and structures live as long as the calls, and null stands for "none".
        unsafe {
            let class = WNDCLASSW { lpfnWndProc: Some(hears), lpszClassName: name, ..Default::default() };
            assert_ne!(RegisterClassW(&class), 0);
            let window = CreateWindowExW(0, name, name, WS_OVERLAPPEDWINDOW, 0, 0, 1, 1, none, none, none, std::ptr::null());
            assert!(!window.is_null());
        }
    }

    /// Not a test of its own: a keeper, and as its browser this program again, which notes its number.
    #[cfg(windows)]
    #[test]
    fn a_keeper_and_its_browser() {
        const BROWSER: &str = "--include-ignored";
        let Some(note) = std::env::var_os(KEEPER) else { return };
        if std::env::args().any(|word| word == BROWSER) {
            a_window_that_saves();
            std::fs::write(note, format!("{}\n", std::process::id())).unwrap();
            // SAFETY: the message is written before it is read. Without one for a minute it is over.
            unsafe {
                use windows_sys::Win32::UI::WindowsAndMessaging::*;
                let mut message = MSG::default();
                SetTimer(std::ptr::null_mut(), 0, 60_000, None);
                while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 && message.message != WM_TIMER {
                    DispatchMessageW(&message);
                }
            }
            return;
        }
        let program = std::env::current_exe().unwrap().into_os_string();
        let words = ["--exact", "agent_screen::signin::tests::a_keeper_and_its_browser", BROWSER];
        std::process::exit(keep_window(std::iter::once(program).chain(words.map(OsString::from))));
    }

    #[cfg(windows)]
    #[test]
    fn a_window_saves_and_ends_with_eva_and_also_ends_with_a_keeper_that_is_killed() {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        for killed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let note = dir.path().join("browser");
            let mut keeper = Command::new(std::env::current_exe().unwrap());
            keeper.args(["--exact", "agent_screen::signin::tests::a_keeper_and_its_browser"]).env(KEEPER, &note);
            let mut keeper = ChildGuard(keeper.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap());
            let until = Instant::now() + Duration::from_secs(20);
            let number: u32 = loop {
                let text = std::fs::read_to_string(&note).unwrap_or_default();
                if let Some(number) = text.strip_suffix('\n') {
                    break number.parse().unwrap();
                }
                assert!(Instant::now() < until, "the browser starts");
                std::thread::sleep(Duration::from_millis(20));
            };
            // SAFETY: the process runs, and the handle, checked for null, has one owner.
            let browser = unsafe {
                let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, number);
                assert!(!handle.is_null());
                OwnedHandle::from_raw_handle(handle)
            };
            // SAFETY: the handle stays open here.
            let ends = |within| unsafe { WaitForSingleObject(browser.as_raw_handle(), within) == WAIT_OBJECT_0 };
            assert!(!ends(300));
            if killed {
                keeper.0.kill().unwrap();
            } else {
                // Windows closes this end when Eva ends in any way.
                drop(keeper.0.stdin.take());
            }
            let begun = Instant::now();
            assert!(ends(20_000), "keeper killed: {killed}");
            // Asked, it saves and ends by itself. With its keeper it ends without a word.
            assert_eq!(note.with_extension("saved").exists(), !killed);
            assert!(begun.elapsed() < SAVES, "{:?}", begun.elapsed());
        }
    }

    /// Not a test of its own: `eva-d sign-in-window` with a script in place of the browser.
    #[cfg(unix)]
    #[test]
    fn a_keeper_of_a_window() {
        let Some(script) = std::env::var_os(KEEPER) else { return };
        std::process::exit(keep_window(["/bin/sh".into(), "-c".into(), script].into_iter()));
    }
    #[cfg(unix)]
    fn kept(script: String) -> Command {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "agent_screen::signin::tests::a_keeper_of_a_window"]).env(KEEPER, script).stdout(Stdio::null());
        hears(&mut cmd);
        cmd
    }

    #[test]
    fn the_first_page_names_the_sites_and_says_when_eva_closes_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::new(dir.path(), &"a".repeat(32)).unwrap();
        let address = first_page(&home, &["https://mail.example.com/?a=1&b=\"><script>"], true).unwrap();
        assert!(address.starts_with("file://") && address.ends_with("sign-in.html"), "{address}");
        let page = std::fs::read_to_string(home.home.join("sign-in.html")).unwrap();
        assert!(page.contains("a=1&amp;b=&quot;>&lt;script>\"") && page.contains(">Open mail.example.com</a>"), "{page}");
        assert!(page.contains("I’ve signed in") && page.contains("while your own browser is closed"));
        assert!(!page.contains("{links}") && !page.contains("{warning}"));
        // In a browser that gets no such links the page does not warn of them.
        first_page(&home, &["https://mail.example.com/"], false).unwrap();
        let page = std::fs::read_to_string(home.home.join("sign-in.html")).unwrap();
        assert!(!page.contains("your own browser is closed") && !page.contains("{warning}"), "{page}");
    }

    #[cfg(unix)]
    #[test]
    fn a_window_that_nobody_ends_closes_after_a_while() {
        let browser = Command::new("sleep").arg("60").spawn().unwrap();
        let (_eva, gone) = mpsc::channel();
        assert_eq!(keep(browser, &gone, Duration::ZERO, LOOK, |_| None), 0);
    }

    #[test]
    fn a_window_counts_as_closed_only_when_one_was_there_and_none_came_back() {
        let closed = |shown: &[(Option<bool>, u32)]| {
            let mut windows = Windows::default();
            shown.iter().flat_map(|(shown, times)| (0..*times).map(|_| *shown)).any(|shown| windows.closed(shown))
        };
        let (open, none, unknown) = (Some(true), Some(false), None);
        assert!(closed(&[(open, 1), (none, LOOKS)]));
        // The browser is still starting, or the system names no windows at all.
        assert!(!closed(&[(none, 500)]) && !closed(&[(open, 1), (unknown, 500)]));
        // Another window came, or the system had no answer in between.
        assert!(!closed(&[(open, 1), (none, LOOKS - 1), (open, 1), (none, LOOKS - 1)]));
        assert!(!closed(&[(open, 1), (none, LOOKS - 1), (unknown, 1), (none, LOOKS - 1)]));
    }

    #[cfg(unix)]
    #[test]
    fn a_browser_whose_window_was_closed_by_hand_saves_and_ends() {
        let dir = tempfile::tempdir().unwrap();
        let start = |name: &str| {
            let (saved, ready) = (dir.path().join(name), dir.path().join(format!("{name}-ready")));
            let script = r#"trap 'echo ok > "$0"; exit 0' WORD; : > "$1"; while :; do sleep 0.05; done"#.replace("WORD", ASKED);
            let browser = hears(Command::new("sh").args(["-c", &script]).arg(&saved).arg(&ready)).spawn().unwrap();
            while !ready.exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            (browser, saved)
        };
        let (_eva, gone) = mpsc::channel();
        let looks = std::cell::Cell::new(0);
        let (browser, saved) = start("closed");
        let pid = browser.id();
        let look = |asked| {
            assert_eq!(asked, pid);
            looks.set(looks.get() + 1);
            Some(looks.get() <= 3)
        };
        assert_eq!(keep(browser, &gone, Duration::from_secs(60), Duration::from_millis(5), look), 0);
        assert!(saved.exists() && looks.get() == 3 + LOOKS, "{} looks", looks.get());
        // One with a window goes on until its time is over.
        let (browser, saved) = start("open");
        let begun = Instant::now();
        assert_eq!(keep(browser, &gone, Duration::from_secs(1), Duration::from_millis(5), |_| Some(true)), 0);
        assert!(saved.exists() && begun.elapsed() >= Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn a_window_that_is_open_gets_the_next_site_and_a_closed_one_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        // Stands in for the browser: the first start stays, a later one hands over and ends.
        let start = |site: &str| {
            let mut cmd = kept(format!(
                "echo {site} >> seen; [ {site} = refused ] && exit 21; [ -e running ] && exit 0; : > running; trap 'rm running; exit 0' {ASKED}; while :; do sleep 0.05; done"
            ));
            cmd.current_dir(dir.path());
            cmd
        };
        let seen = |count: usize| {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                let text = std::fs::read_to_string(dir.path().join("seen")).unwrap_or_default();
                if text.lines().count() >= count && dir.path().join("running").exists() || Instant::now() > until {
                    return text;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        let windows = SignIns::default();
        windows.show("demo", Path::new("demo-browser"), start("one")).unwrap();
        assert_eq!(seen(1), "one\n");
        let first = windows.0.lock().unwrap()["demo"].keeper.0.id();
        windows.show("demo", Path::new("demo-browser"), start("two")).unwrap();
        assert_eq!(seen(2), "one\ntwo\n");
        assert_eq!(windows.0.lock().unwrap()["demo"].keeper.0.id(), first);
        assert_eq!(windows.show("demo", Path::new("demo-browser"), start("refused")), Err("window busy"));
        std::fs::write(dir.path().join("seen"), "one\ntwo\n").unwrap();
        windows.finish("demo");
        assert!(!windows.open("demo"));
        windows.show("demo", Path::new("demo-browser"), start("three")).unwrap();
        assert_eq!(seen(3), "one\ntwo\nthree\n");
        assert!(windows.open("demo"));
        windows.finish("demo");
    }
    /// `pkill -9 eva-d` reaches the keeper too. On Linux the system then asks the browser to close.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_window_closes_and_saves_also_when_its_keeper_is_killed() {
        let dir = tempfile::tempdir().unwrap();
        let (saved, ready) = (dir.path().join("saved"), dir.path().join("ready"));
        // It ends by itself after half a minute, in case nobody asks it.
        let script = format!("trap 'echo ok > {}; exit 0' {ASKED}; : > {}; for i in $(seq 300); do sleep 0.1; done", saved.display(), ready.display());
        let mut keeper = kept(script).stdin(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let until = |file: &Path| {
            let end = Instant::now() + Duration::from_secs(10);
            while !file.exists() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            file.exists()
        };
        assert!(until(&ready) && !saved.exists());
        keeper.kill().unwrap();
        keeper.wait().unwrap();
        assert!(until(&saved));
    }

    #[cfg(unix)]
    #[test]
    fn a_window_closes_and_keeps_its_cookies_when_eva_is_done_or_gone() {
        for killed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (saved, ready) = (dir.path().join("saved"), dir.path().join("ready"));
            let windows = SignIns::default();
            let browser = format!(
                "trap 'echo ok > {}; exit 0' {ASKED}; : > {}; while :; do sleep 0.05; done",
                saved.display(),
                ready.display()
            );
            windows.show("demo", Path::new("demo-browser"), kept(browser)).unwrap();
            let until = |done: &dyn Fn() -> bool| {
                let end = Instant::now() + Duration::from_secs(10);
                while !done() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(20));
                }
            };
            until(&|| ready.exists());
            assert!(windows.open("demo"));
            if killed {
                // The system closes this end when Eva ends in any way. None of her code runs then.
                drop(windows.0.lock().unwrap().get_mut("demo").unwrap().keeper.0.stdin.take());
                until(&|| !windows.open("demo"));
            } else {
                windows.finish("demo");
            }
            assert!(saved.exists());
            assert!(!windows.open("demo"));
        }
    }
}

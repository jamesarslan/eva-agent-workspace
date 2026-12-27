//! The clipboard, through the programs that a system has for it. Over ssh a copied text goes to the
//! terminal, which knows the clipboard of the computer in front of the person.

use base64::Engine;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The largest picture is 10 MB. As a file that was not made smaller it can be much larger.
const MOST_BYTES: u64 = 64 * 1024 * 1024;
/// A program that asks the owner of the clipboard can wait for an answer that never comes.
const PATIENCE: Duration = Duration::from_secs(8);
/// Terminals drop a longer text without a word. Most take 100,000 bytes in base64.
const THROUGH_TERMINAL: usize = 74_000;

const PICTURES: [(&str, &str); 4] = [("image/png", "png"), ("image/jpeg", "jpg"), ("image/webp", "webp"), ("image/gif", "gif")];

/// Files first: a copied file also has a small picture of itself on the clipboard. Prints what it
/// found, then one path on each line, or the text that lies beside a picture.
const MAC_READ: &str = r#"
ObjC.import('AppKit');
function run(argv) {
  const board = $.NSPasteboard.generalPasteboard;
  const only = $.NSDictionary.dictionaryWithObjectForKey(true, $.NSPasteboardURLReadingFileURLsOnlyKey);
  const urls = board.readObjectsForClassesOptions($.NSArray.arrayWithObject($.NSURL), only);
  if (!urls.isNil() && urls.count > 0)
    return 'files\n' + ObjC.unwrap(urls).map(url => ObjC.unwrap(url.path)).join('\n');
  let data = board.dataForType('public.png');
  if (data.isNil()) {
    const image = $.NSBitmapImageRep.imageRepWithData(board.dataForType('public.tiff'));
    if (!image.isNil()) data = image.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $.NSDictionary.dictionary);
  }
  if (data.isNil() || !data.writeToFileAtomically(argv[0], true)) return 'text';
  const beside = board.stringForType('public.utf8-plain-text');
  return 'picture\n' + (beside.isNil() ? '' : ObjC.unwrap(beside));
}"#;

const WINDOWS_READ: &str = r"
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$board = [Windows.Forms.Clipboard]
if ($board::ContainsFileDropList()) { 'files'; $board::GetFileDropList() }
elseif ($board::ContainsImage()) {
  $board::GetImage().Save($env:EVA_PICTURE, [Drawing.Imaging.ImageFormat]::Png)
  [Console]::WriteLine('picture'); [Console]::Write($board::GetText())
}
elseif ($board::ContainsText()) { [Console]::WriteLine('text'); [Console]::Write($board::GetText()) }";

const WINDOWS_WRITE: &str = "[Console]::InputEncoding = [Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())";

/// Runs the programs, so that a test never touches the clipboard of a person.
pub(crate) trait Programs: Send {
    /// What the program printed. `None` when it is not there or did not work.
    fn read(&self, program: &str, args: &[&str], env: &[(&str, &Path)]) -> Option<Vec<u8>>;
    /// Give the program a text.
    fn write(&self, program: &str, args: &[&str], text: &str) -> bool;
    fn var(&self, name: &str) -> Option<OsString>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum System {
    Mac,
    Windows,
    Other,
}

impl System {
    fn here() -> Self {
        if cfg!(target_os = "macos") { Self::Mac } else if cfg!(windows) { Self::Windows } else { Self::Other }
    }
}

/// What was copied last.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Copied {
    Files(Vec<PathBuf>),
    /// It was saved as the file that was asked for.
    Picture(PathBuf),
    Text(String),
    /// Nothing that can be used here, and why.
    Nothing(&'static str),
}

/// How a text got to the clipboard.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Done,
    /// The terminal has to do it when it gets this.
    Terminal(String),
    TooLong,
}

pub(crate) struct Board {
    programs: Box<dyn Programs>,
    system: System,
}

/// Whether the person sits at another computer, so that no window opens in front of them.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn far() -> bool {
    !cfg!(test) && Board::here().far()
}

impl Board {
    #[cfg(not(test))]
    pub(crate) fn here() -> Self {
        Self { programs: Box::new(ThisComputer), system: System::here() }
    }

    /// No test gets to the clipboard of a person. It finds the programs of [`fake::have`].
    #[cfg(test)]
    pub(crate) fn here() -> Self {
        let (programs, system) = fake::here();
        Self::with(Box::new(programs), system)
    }

    #[cfg(test)]
    fn with(programs: Box<dyn Programs>, system: System) -> Self {
        Self { programs, system }
    }

    fn has(&self, name: &str) -> bool {
        self.programs.var(name).is_some_and(|value| !value.is_empty())
    }

    /// The person sits at another computer, with another clipboard.
    fn far(&self) -> bool {
        self.has("SSH_CONNECTION") || self.has("SSH_TTY")
    }

    /// Look at the clipboard. A picture is saved as `picture` with the ending of its kind.
    pub(crate) fn read(&self, picture: &Path) -> Copied {
        const EMPTY: &str = "There is nothing to paste on the clipboard.";
        const FAR: &str = "The clipboard is on the computer in front of you, and this chat runs on another one. Copy the file to this computer, then use /file and its path.";
        const MISSING: &str = "To paste a picture, install wl-clipboard (Wayland) or xclip (X11).";
        let text = |bytes: Option<Vec<u8>>| match bytes.map(|b| String::from_utf8_lossy(&b).into_owned()) {
            Some(text) if !text.is_empty() => Copied::Text(text),
            _ => Copied::Nothing(EMPTY),
        };
        let saved = picture.with_extension("png");
        match self.system {
            System::Mac | System::Windows if self.far() => Copied::Nothing(FAR),
            System::Mac => {
                let place = saved.to_string_lossy();
                let said = self.programs.read("osascript", &["-l", "JavaScript", "-e", MAC_READ, &place], &[]);
                // It ends what it prints with a line of its own.
                let said = said.map(|said| said.strip_suffix(b"\n").map_or(said.clone(), <[u8]>::to_vec));
                found(said.as_deref(), saved.clone()).unwrap_or_else(|| text(self.programs.read("pbpaste", &[], &[])))
            }
            System::Windows => {
                let args = ["-NoProfile", "-NonInteractive", "-STA", "-Command", WINDOWS_READ];
                let said = self.programs.read("powershell", &args, &[("EVA_PICTURE", &saved)]);
                found(said.as_deref(), saved).unwrap_or_else(|| {
                    text(said.and_then(|said| said.strip_prefix(b"text\r\n").map(<[u8]>::to_vec)))
                })
            }
            System::Other => {
                let wayland = ("wl-paste", &["--list-types"][..], &["--no-newline", "--type"][..], "WAYLAND_DISPLAY");
                let x11 = ("xclip", &["-selection", "clipboard", "-o", "-t", "TARGETS"][..], &["-selection", "clipboard", "-o", "-t"][..], "DISPLAY");
                let mut answered = false;
                for (program, list, get, needs) in [wayland, x11] {
                    if !self.has(needs) {
                        continue;
                    }
                    // An empty clipboard is an error for both of them. A missing program is one too.
                    let Some(kinds) = self.programs.read(program, list, &[]) else { continue };
                    answered = true;
                    let kinds = String::from_utf8_lossy(&kinds).into_owned();
                    let get = |kind: &str| self.programs.read(program, &[get, &[kind]].concat(), &[]);
                    match self.offered(&kinds, get, picture) {
                        Copied::Nothing(_) => {}
                        found => return found,
                    }
                }
                Copied::Nothing(match () {
                    () if answered => EMPTY,
                    () if self.far() => FAR,
                    () => MISSING,
                })
            }
        }
    }

    /// The best of the `kinds` that the clipboard offers, as [`means_text`] says.
    fn offered(&self, kinds: &str, get: impl Fn(&str) -> Option<Vec<u8>>, picture: &Path) -> Copied {
        let kinds: Vec<&str> = kinds.lines().map(str::trim).collect();
        if kinds.contains(&"text/uri-list") {
            let list = get("text/uri-list").unwrap_or_default();
            let paths: Option<Vec<PathBuf>> = String::from_utf8_lossy(&list)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'))
                .map(|address| eva_tui::dropped_paths(address, None)?.pop())
                .collect();
            if let Some(paths) = paths.filter(|paths| !paths.is_empty()) {
                return Copied::Files(paths);
            }
        }
        let texts = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
        let text = texts.iter().filter(|kind| kinds.contains(kind)).find_map(|kind| get(kind).filter(|bytes| !bytes.is_empty()));
        let text = text.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        for (kind, ending) in PICTURES {
            if !kinds.contains(&kind) || text.as_deref().is_some_and(means_text) {
                continue;
            }
            let path = picture.with_extension(ending);
            if get(kind).filter(|bytes| !bytes.is_empty()).is_some_and(|bytes| std::fs::write(&path, bytes).is_ok()) {
                return Copied::Picture(path);
            }
        }
        text.map_or(Copied::Nothing(""), Copied::Text)
    }

    /// Put `text` on the clipboard.
    pub(crate) fn write(&self, text: &str) -> Way {
        const UNKNOWN: &[(&str, &[&str], &str)] = &[
            ("wl-copy", &[], "WAYLAND_DISPLAY"),
            ("xclip", &["-selection", "clipboard", "-i"], "DISPLAY"),
            ("xsel", &["--clipboard", "--input"], "DISPLAY"),
        ];
        let done = !self.far() && match self.system {
            System::Mac => self.programs.write("pbcopy", &[], text),
            System::Windows => self.programs.write("powershell", &["-NoProfile", "-NonInteractive", "-Command", WINDOWS_WRITE], text),
            System::Other => UNKNOWN.iter().any(|(program, args, needs)| self.has(needs) && self.programs.write(program, args, text)),
        };
        if done {
            return Way::Done;
        }
        if text.len() > THROUGH_TERMINAL {
            return Way::TooLong;
        }
        let plain = format!("\x1b]52;c;{}\x07", base64::engine::general_purpose::STANDARD.encode(text));
        // tmux takes the sequence itself, or hands it on when it is wrapped. Its settings decide.
        let wrapped = if self.has("TMUX") { format!("\x1bPtmux;{}\x1b\\", plain.replace('\x1b', "\x1b\x1b")) } else { String::new() };
        Way::Terminal(plain + &wrapped)
    }
}

/// What the script of macOS or Windows says it found, unless that is only text.
fn found(said: Option<&[u8]>, picture: PathBuf) -> Option<Copied> {
    let said = String::from_utf8_lossy(said?).into_owned();
    let (what, rest) = said.split_once('\n').unwrap_or((&said, ""));
    match what.trim() {
        "files" => Some(Copied::Files(rest.lines().filter(|line| !line.is_empty()).map(PathBuf::from).collect())),
        "picture" if means_text(rest) => Some(Copied::Text(rest.into())),
        "picture" => Some(Copied::Picture(picture)),
        _ => None,
    }
}

/// Whether the text that lies beside a picture is what was meant, as on the web page: a copied table
/// brings its text and a picture of it. A picture from a browser can bring its own address.
fn means_text(text: &str) -> bool {
    let text = text.trim();
    let address = !text.contains(char::is_whitespace) && ["http://", "https://", "file:", "data:"].iter().any(|start| text.starts_with(start));
    !text.is_empty() && !address
}

struct ThisComputer;

fn command(program: &str, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command.args(args).stderr(Stdio::null());
    // The programs of macOS read and write in this one's letters.
    if cfg!(target_os = "macos") {
        command.env("LC_ALL", "en_US.UTF-8");
    }
    command
}

impl Programs for ThisComputer {
    fn read(&self, program: &str, args: &[&str], env: &[(&str, &Path)]) -> Option<Vec<u8>> {
        let mut command = command(program, args);
        command.envs(env.iter().copied()).stdin(Stdio::null()).stdout(Stdio::piped());
        let mut child = command.spawn().ok()?;
        let out = child.stdout.take()?;
        let (send, said) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = out.take(MOST_BYTES).read_to_end(&mut bytes);
            let _ = send.send(read.is_ok().then_some(bytes));
        });
        let bytes = said.recv_timeout(PATIENCE).ok().flatten();
        if bytes.is_none() {
            let _ = child.kill();
        }
        child.wait().ok().filter(|status| status.success()).and(bytes)
    }

    fn write(&self, program: &str, args: &[&str], text: &str) -> bool {
        // wl-copy and xclip stay behind to hand the text out. They must not hold on to this terminal.
        let Ok(mut child) = command(program, args).stdin(Stdio::piped()).stdout(Stdio::null()).spawn() else { return false };
        let written = child.stdin.take().is_some_and(|mut stdin| stdin.write_all(text.as_bytes()).is_ok());
        let end = Instant::now() + PATIENCE;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return written && status.success(),
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }

    fn var(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name)
    }
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::{Arc, Mutex};

    thread_local! {
        static HERE: std::cell::RefCell<(Fake, System)> = std::cell::RefCell::new((Fake::default(), System::here()));
    }

    #[cfg(feature = "full")]
    /// Let this test have these programs.
    pub(crate) fn have(fake: &Fake, system: System) {
        HERE.with_borrow_mut(|here| *here = (fake.clone(), system));
    }

    pub(super) fn here() -> (Fake, System) {
        HERE.with_borrow(Clone::clone)
    }

    /// Programs that only exist in a test: what each one prints, and what was written.
    #[derive(Clone, Default)]
    pub(crate) struct Fake {
        pub(crate) env: Vec<&'static str>,
        /// A program, a word among its arguments, and what it prints.
        pub(crate) says: Vec<(&'static str, &'static str, Vec<u8>)>,
        pub(crate) takes: Vec<&'static str>,
        pub(crate) written: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl Programs for Fake {
        fn read(&self, program: &str, args: &[&str], _: &[(&str, &Path)]) -> Option<Vec<u8>> {
            let same = |(name, word, _): &&(&str, &str, Vec<u8>)| *name == program && (word.is_empty() || args.contains(word));
            self.says.iter().find(same).map(|(_, _, bytes)| bytes.clone())
        }
        fn write(&self, program: &str, _: &[&str], text: &str) -> bool {
            let there = self.takes.contains(&program);
            if there {
                self.written.lock().unwrap().push((program.into(), text.into()));
            }
            there
        }
        fn var(&self, name: &str) -> Option<OsString> {
            self.env.contains(&name).then(|| "x".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::Fake;
    use super::*;

    fn board(system: System, fake: &Fake) -> Board {
        Board::with(Box::new(fake.clone()), system)
    }

    #[test]
    #[cfg(unix)]
    fn a_program_that_fails_or_is_missing_gives_nothing() {
        let run = |script| ThisComputer.read("sh", &["-c", script], &[("EVA_PICTURE", Path::new("/tmp/demo"))]);
        assert_eq!(run("printf \"$EVA_PICTURE\"").unwrap(), b"/tmp/demo");
        assert_eq!(run("printf half; exit 1"), None);
        assert_eq!(ThisComputer.read("eva-no-such-program", &[], &[]), None);
        assert!(ThisComputer.write("sh", &["-c", "test \"$(cat)\" = 'caf\u{e9}'"], "caf\u{e9}"));
        assert!(!ThisComputer.write("eva-no-such-program", &[], "x"));
    }

    #[test]
    fn a_mac_gives_files_then_a_picture_then_text() {
        let picture = Path::new("/tmp/demo/1");
        let mut fake = Fake { says: vec![("osascript", "", b"files\n/home/user/a b.png\n/home/user/c.pdf\n".to_vec()), ("pbpaste", "", b"hi".to_vec())], ..Fake::default() };
        assert_eq!(board(System::Mac, &fake).read(picture), Copied::Files(vec!["/home/user/a b.png".into(), "/home/user/c.pdf".into()]));
        fake.says[0].2 = b"picture\n".to_vec();
        assert_eq!(board(System::Mac, &fake).read(picture), Copied::Picture("/tmp/demo/1.png".into()));
        // A copied table brings a picture of itself, and a copied picture its address.
        fake.says[0].2 = b"picture\nItem\tPrice\nDoor\t7\n\n".to_vec();
        assert_eq!(board(System::Mac, &fake).read(picture), Copied::Text("Item\tPrice\nDoor\t7\n".into()));
        fake.says[0].2 = b"picture\nhttps://example.com/door.png\n".to_vec();
        assert_eq!(board(System::Mac, &fake).read(picture), Copied::Picture("/tmp/demo/1.png".into()));
        fake.says[0].2 = b"text\n".to_vec();
        assert_eq!(board(System::Mac, &fake).read(picture), Copied::Text("hi".into()));
        fake.env = vec!["SSH_CONNECTION"];
        assert!(matches!(board(System::Mac, &fake).read(picture), Copied::Nothing(why) if why.contains("/file")));
    }

    #[test]
    fn windows_tells_all_of_it_in_one_go() {
        let says = |bytes: &[u8]| Fake { says: vec![("powershell", "", bytes.to_vec())], ..Fake::default() };
        let read = |bytes: &[u8]| board(System::Windows, &says(bytes)).read(Path::new("/tmp/demo/1"));
        assert_eq!(read(b"files\r\nC:\\Users\\demo\\a.png\r\n"), Copied::Files(vec!["C:\\Users\\demo\\a.png".into()]));
        assert_eq!(read(b"picture\r\n"), Copied::Picture("/tmp/demo/1.png".into()));
        assert_eq!(read(b"picture\r\nItem\tPrice\r\n"), Copied::Text("Item\tPrice\r\n".into()));
        assert_eq!(read(b"text\r\none\r\ntwo"), Copied::Text("one\r\ntwo".into()));
        assert!(matches!(read(b""), Copied::Nothing(_)));
    }

    #[test]
    fn linux_asks_wayland_and_x11_what_they_have() {
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().join("a b.png");
        std::fs::write(&there, "x").unwrap();
        let picture = dir.path().join("1");
        let list = format!("file://{}\r\n", there.display().to_string().replace(' ', "%20"));
        let mut fake = Fake {
            env: vec!["WAYLAND_DISPLAY", "DISPLAY"],
            says: vec![
                ("wl-paste", "--list-types", b"text/uri-list\ntext/plain\n".to_vec()),
                ("wl-paste", "text/uri-list", list.into_bytes()),
                ("xclip", "TARGETS", b"TARGETS\nimage/jpeg\nimage/png\n".to_vec()),
                ("xclip", "image/png", b"\x89PNG".to_vec()),
            ],
            ..Fake::default()
        };
        assert_eq!(board(System::Other, &fake).read(&picture), Copied::Files(vec![there]));
        fake.env = vec!["DISPLAY"];
        assert_eq!(board(System::Other, &fake).read(&picture), Copied::Picture(dir.path().join("1.png")));
        assert_eq!(std::fs::read(dir.path().join("1.png")).unwrap(), b"\x89PNG");
        // A copied table offers both.
        fake.says[2].2 = b"image/png\ntext/plain;charset=utf-8\n".to_vec();
        fake.says.push(("xclip", "text/plain;charset=utf-8", b"Item\tPrice\n".to_vec()));
        assert_eq!(board(System::Other, &fake).read(&picture), Copied::Text("Item\tPrice\n".into()));
        fake.says = vec![("xclip", "TARGETS", b"TARGETS\nUTF8_STRING\n".to_vec()), ("xclip", "UTF8_STRING", b"hi".to_vec())];
        assert_eq!(board(System::Other, &fake).read(&picture), Copied::Text("hi".into()));
        fake.says.clear();
        assert!(matches!(board(System::Other, &fake).read(&picture), Copied::Nothing(why) if why.contains("xclip")));
    }

    #[test]
    fn a_copied_text_goes_to_the_program_or_to_the_terminal() {
        let fake = Fake { env: vec!["DISPLAY"], takes: vec!["pbcopy", "xsel"], ..Fake::default() };
        assert_eq!((board(System::Mac, &fake).write("one"), board(System::Other, &fake).write("two")), (Way::Done, Way::Done));
        assert_eq!(*fake.written.lock().unwrap(), [("pbcopy".to_string(), "one".to_string()), ("xsel".into(), "two".into())]);

        let far = Fake { env: vec!["SSH_TTY"], ..fake.clone() };
        assert_eq!(board(System::Mac, &far).write("hello"), Way::Terminal("\x1b]52;c;aGVsbG8=\x07".into()));
        assert_eq!(fake.written.lock().unwrap().len(), 2, "the far clipboard stays as it is");
        let tmux = Fake { env: vec!["SSH_TTY", "TMUX"], ..Fake::default() };
        let wrapped = "\x1b]52;c;aGVsbG8=\x07\x1bPtmux;\x1b\x1b]52;c;aGVsbG8=\x07\x1b\\";
        assert_eq!(board(System::Other, &tmux).write("hello"), Way::Terminal(wrapped.into()));
        assert_eq!(board(System::Other, &tmux).write(&"x".repeat(THROUGH_TERMINAL + 1)), Way::TooLong);
    }
}

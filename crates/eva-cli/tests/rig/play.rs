//! Plays one case and says what was not as it must be. `README.md` beside this file lists the words
//! that a case can use.

use super::model::Model;
use super::pane::{Answers, Pane};
use super::term::Term;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

const PROGRAM: &str = "EVA_RIG_PROGRAM";
/// The words after the program that open a chat, and those that open the first page.
const CHAT: (&str, &str) = ("EVA_RIG_CHAT", "chat --local --server {server} --model demo-model --no-web --no-kits --no-plugins");
const RUN: &str = "run --server {server} --model demo-model --no-web --no-kits --no-plugins";
/// Programs that would reach the clipboard, the browser or another window of the person who runs
/// the tests. Each one only writes down that it was called, unless the case says what it does.
const STAND_INS: [&str; 14] = ["open", "osascript", "pbcopy", "pbpaste", "powershell", "powershell.exe", "security", "wl-copy", "wl-paste", "wslpath", "xclip", "xdg-open", "xsel", "terminal-notifier"];

pub fn program() -> PathBuf {
    std::env::var_os(PROGRAM).map_or_else(|| env!("CARGO_BIN_EXE_eva").into(), PathBuf::from)
}

/// Why a case did not hold. With `late`, this computer was too busy to say.
pub struct Fault {
    pub late: bool,
    pub why: Vec<String>,
}

struct Place {
    all: tempfile::TempDir,
}

impl Place {
    fn at(&self, name: &str) -> PathBuf {
        self.all.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.at(name)).unwrap_or_default()
    }
}

/// A data folder with this safety level, made once by the program itself.
fn at_level(turbo: bool) -> &'static Path {
    static HOMES: [OnceLock<PathBuf>; 2] = [const { OnceLock::new() }; 2];
    HOMES[usize::from(turbo)].get_or_init(|| {
        let home = tempfile::tempdir().expect("a folder").keep();
        let path = "/usr/bin:/bin:/usr/sbin:/sbin";
        let done = Command::new(program())
            .args(if turbo { &["level", "turbo", "--confirm", "turbo"][..] } else { &["level", "safe"] })
            .env_clear()
            .envs([("HOME", home.as_os_str()), ("USERPROFILE", home.as_os_str()), ("EVA_HOME", home.as_os_str()), ("PATH", path.as_ref())])
            .env("EVA_NO_FIXED_PATHS", "1")
            .stdin(Stdio::null())
            .output()
            .expect("the program");
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        home
    })
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a folder");
    for entry in fs::read_dir(from).expect("a folder").flatten() {
        let (kind, to) = (entry.file_type().expect("its kind"), to.join(entry.file_name()));
        if kind.is_dir() {
            copy(&entry.path(), &to);
        } else if kind.is_file() {
            fs::copy(entry.path(), to).expect("a copy");
        }
    }
}

/// On a Mac nothing in a case can reach another computer, another server here, the clipboard or
/// the keychain. On Linux, run the tests in a network of their own: `unshare -rn`.
fn fenced(port: u16) -> Vec<String> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let rules = format!(
        "(version 1)(allow default)(deny network-outbound (remote ip \"*:*\"))(allow network-outbound (remote ip \"localhost:{port}\"))\
         (deny mach-lookup (global-name \"com.apple.pasteboard.1\") (global-name \"com.apple.SecurityServer\") (global-name \"com.apple.securityd.xpc\"))"
    );
    ["/usr/bin/sandbox-exec", "-p", &rules].map(String::from).to_vec()
}

fn bytes(piece: &Value) -> Vec<u8> {
    let text = piece.as_str().or(piece["text"].as_str());
    if let Some(hex) = piece["hex"].as_str() {
        return (0..hex.len() / 2).map(|n| u8::from_str_radix(&hex[2 * n..2 * n + 2], 16).expect("hex")).collect();
    }
    text.unwrap_or_default().repeat(piece["times"].as_u64().unwrap_or(1) as usize).into_bytes()
}

fn close_up(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn list(value: &Value) -> Vec<String> {
    match value {
        Value::String(one) => vec![one.clone()],
        many => many.as_array().into_iter().flatten().map(|v| String::from_utf8_lossy(&bytes(v)).into_owned()).collect(),
    }
}

struct Play<'a> {
    case: &'a Value,
    place: Place,
    model: Model,
    env: Vec<(String, String)>,
    pane: Pane,
    why: Vec<String>,
    tight: bool,
}

pub fn play(case: &Value) -> Result<Duration, Fault> {
    let start = Instant::now();
    let place = Place { all: tempfile::Builder::new().prefix("rig").tempdir().expect("a folder") };
    let work = place.at("demo-repo");
    copy(at_level(case["ask"] != true), &place.at("eva-home"));
    for name in ["demo-repo", "home", "tmp", "bin"] {
        fs::create_dir_all(place.at(name)).expect("a folder");
    }
    let log = place.at("called").display().to_string();
    for name in STAND_INS {
        let does = case["programs"][name].as_str().unwrap_or("exit 1");
        let path = place.at("bin").join(name);
        fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >>'{log}'\n{does}\n")).expect("a file");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("its mode");
    }
    let mut env: Vec<(String, String)> = [
        ("TERM", "xterm-256color"),
        ("LANG", "en_US.UTF-8"),
        ("SHELL", "/bin/sh"),
        ("PS1", "PROMPT> "),
        ("EVA_NO_FIXED_PATHS", "1"),
        ("BASH_SILENCE_DEPRECATION_WARNING", "1"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_AUTHOR_NAME", "Demo"),
        ("GIT_AUTHOR_EMAIL", "demo@example.com"),
        ("GIT_COMMITTER_NAME", "Demo"),
        ("GIT_COMMITTER_EMAIL", "demo@example.com"),
    ]
    .map(|(n, v)| (n.into(), v.into()))
    .to_vec();
    for (name, folder) in [("HOME", "home"), ("USERPROFILE", "home"), ("EVA_HOME", "eva-home"), ("TMPDIR", "tmp"), ("RIG", "")] {
        env.push((name.into(), place.at(folder).display().to_string()));
    }
    env.push(("PATH".into(), format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", place.at("bin").display())));
    env.push(("EVA".into(), program().display().to_string()));
    let model = Model::start(&case["model"], &case["models"], case["window"].as_u64().unwrap_or(65_536));
    env.push(("PORT".into(), model.port.to_string()));
    for (name, value) in case["env"].as_object().into_iter().flatten() {
        env.retain(|(n, _)| n != name);
        if let Some(value) = value.as_str() {
            env.push((name.clone(), value.replace("{port}", &model.port.to_string())));
        }
    }
    if let Some(script) = case["before"].as_str() {
        let done = Command::new("/bin/sh").args(["-ec", script]).current_dir(&work).env_clear().envs(env.clone()).output().expect("a shell");
        assert!(done.status.success(), "{}: {}", case["id"], String::from_utf8_lossy(&done.stderr));
    }
    let pane = open(case, &case["start"], &place, &model, &env);
    let tight = case["do"].as_array().into_iter().flatten().any(|s| s.as_u64().is_some_and(|ms| ms <= 60));
    let mut play = Play { case, place, model, env, pane, why: Vec::new(), tight };
    play.ready();
    play.steps(&case["do"]);
    play.wants();
    let late = play.tight && *play.pane.late.lock().unwrap() > Duration::from_millis(12);
    play.end();
    if play.why.is_empty() {
        return Ok(start.elapsed());
    }
    Err(Fault { late, why: play.why })
}

fn open(case: &Value, args: &Value, place: &Place, model: &Model, env: &[(String, String)]) -> Pane {
    let server = case["server"].as_str().map_or_else(|| format!("http://127.0.0.1:{}", model.port), String::from);
    let words = |text: &str| text.split_whitespace().map(|w| w.replace("{server}", &server)).collect::<Vec<_>>();
    let surface = case["surface"].as_str().unwrap_or("chat");
    let mut line = fenced(model.port);
    line.push(program().display().to_string());
    match surface {
        "chat" => {
            line.extend(words(&std::env::var(CHAT.0).unwrap_or_else(|_| CHAT.1.into())));
            if case["ask"].is_null() {
                line.extend(["--allow", "all"].map(String::from));
            }
        }
        "run" => {
            line.extend(words(RUN));
            if case["ask"].is_null() {
                line.extend(["--allow", "all"].map(String::from));
            }
        }
        _ => {}
    }
    line.extend(list(args).iter().map(|w| w.replace("{server}", &server)));
    // The number of the program is written down, and its end is seen.
    let first = "echo $$ >\"$RIG/pid\"; exec \"$@\"";
    let command: Vec<String> = match (case["shell"].as_bool(), case["line"].as_str()) {
        (Some(true), _) => ["/bin/bash", "--norc", "--noprofile", "-i"].map(String::from).to_vec(),
        // Eva in a line of a shell, as "$@": for pipes and the like.
        (_, Some(shell)) => [vec!["/bin/sh".into(), "-c".into(), format!("{shell}\necho \"[exit $?]\"; read x"), "sh".into()], line.clone()].concat(),
        _ => [vec!["/bin/sh".into(), "-c".into(), format!("sh -c '{first}' sh \"$@\"; echo \"[exit $?]\"; read x"), "sh".into()], line.clone()].concat(),
    };
    let size = case["size"].as_array().map_or((100, 30), |s| (s[0].as_u64().unwrap_or(0) as usize, s[1].as_u64().unwrap_or(0) as usize));
    let mut term = Term::new(size.0.max(1), size.1.max(1));
    term.reflow = case["reflow"] != false;
    term.wide_dots = case["wide_dots"] == true;
    let answers = match case["answers"].as_str() {
        None => Answers::All,
        Some("few") => Answers::Few,
        _ => Answers::None,
    };
    let pane = Pane::open(&command, &place.at("demo-repo"), env, term, (answers, case["answers_after"].as_u64().unwrap_or(0)), case["slow"].as_u64());
    if case["shell"] == true {
        // A person's own shell, with Eva typed into it.
        let quoted: Vec<String> = line.iter().map(|w| format!("'{w}'")).collect();
        fs::write(place.at("bin").join("eva-here"), format!("#!/bin/sh\nset -- {}\n{first}\n", quoted.join(" "))).expect("a file");
        fs::set_permissions(place.at("bin").join("eva-here"), fs::Permissions::from_mode(0o755)).expect("its mode");
        pane.until(5_000, |p| p.term.screen().iter().any(|row| row.contains("PROMPT>")));
        pane.send(Instant::now(), b"eva-here\r".to_vec());
    }
    pane
}

impl Play<'_> {
    fn fault(&mut self, why: String) {
        self.why.push(why);
    }

    fn pid(&self) -> String {
        self.place.text("pid").trim().into()
    }

    /// The line takes letters: one is typed, seen, and taken away again.
    fn ready(&mut self) {
        if self.case["surface"].as_str().is_some_and(|s| s != "chat") || self.case["ready"] == false {
            return;
        }
        let end = Instant::now() + Duration::from_secs(30);
        while !self.pane.raw_mode() || self.pid().is_empty() {
            if Instant::now() > end || self.pane.text().contains("[exit ") {
                return self.fault(format!("it never took keys:\n{}", self.pane.text()));
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.pane.send(Instant::now(), "Ж".into());
        let seen = |p: &super::pane::Paper| p.term.screen().iter().any(|row| row.contains('Ж'));
        if !self.pane.until(20_000, seen) {
            return self.fault(format!("a typed letter was not shown:\n{}", self.pane.text()));
        }
        thread::sleep(Duration::from_millis(80));
        self.pane.send(Instant::now(), vec![0x7f]);
        if !self.pane.until(5_000, |p| !seen(p)) {
            self.fault("the letter stayed after Backspace".into());
        }
        thread::sleep(Duration::from_millis(120));
    }

    fn steps(&mut self, steps: &Value) {
        let mut at = Instant::now();
        for step in steps.as_array().into_iter().flatten() {
            if !self.why.is_empty() {
                return;
            }
            if let Some(ms) = step.as_u64() {
                at += Duration::from_millis(ms);
                continue;
            }
            if step.is_string() || step["text"].is_string() || step["hex"].is_string() {
                let here = self.place.all.path().display().to_string();
                let typed = match step.as_str().filter(|text| text.contains("{rig}")) {
                    Some(text) => text.replace("{rig}", &here).into_bytes(),
                    None => bytes(step),
                };
                self.pane.send(at, typed);
                continue;
            }
            thread::sleep(at.saturating_duration_since(Instant::now()));
            self.step(step);
            at = Instant::now();
        }
        thread::sleep(at.saturating_duration_since(Instant::now()));
    }

    fn step(&mut self, step: &Value) {
        let ms = step["ms"].as_u64().unwrap_or(10_000);
        if let Some(text) = step["until"].as_str() {
            let text = close_up(text);
            if !self.pane.until(ms, |p| close_up(&p.term.lines().join("")).contains(&text)) {
                let seen = self.pane.text();
                self.fault(format!("{text:?} was not seen within {ms} ms:\n{seen}"));
            }
        } else if let Some(text) = step["gone"].as_str() {
            let text = close_up(text);
            if !self.pane.until(ms, |p| !close_up(&p.term.screen().join("")).contains(&text)) {
                self.fault(format!("{text:?} was still there after {ms} ms"));
            }
        } else if let Some(n) = step["asked"].as_u64() {
            let model = self.model.clone();
            if !self.pane.until(ms, |_| model.asked.lock().unwrap().len() >= n as usize) {
                let seen = self.pane.text();
                self.fault(format!("no request number {n} within {ms} ms:\n{seen}"));
            }
        } else if let Some(size) = step["size"].as_array() {
            let n = |i: usize| size[i].as_u64().unwrap_or(1) as usize;
            self.pane.resize(n(0), n(1));
        } else if let Some(name) = step["signal"].as_str() {
            let _ = Command::new("/bin/kill").args([&format!("-{name}"), &self.pid()]).status();
        } else if let Some(script) = step["sh"].as_str() {
            self.shell(script, ms, step["must"] != false);
        } else if let Some(most) = step["bytes"].as_u64() {
            let before = self.pane.paper.lock().unwrap().raw.len();
            thread::sleep(Duration::from_millis(ms));
            let more = self.pane.paper.lock().unwrap().raw.len() - before;
            if more as u64 > most {
                self.fault(format!("{more} bytes in {ms} ms, not at most {most}"));
            }
        } else if step["idle"] == true {
            self.idle(ms);
        } else if step["end"] == true {
            let begun = Instant::now();
            if !self.pane.until(ms, |p| p.closed || p.term.lines().iter().any(|l| l.contains("[exit "))) {
                let seen = self.pane.text();
                self.fault(format!("it had not ended after {} ms:\n{seen}", begun.elapsed().as_millis()));
            }
        } else if !step["again"].is_null() {
            // Another window of the same person, after or beside the first one.
            let case = self.case.clone();
            let _ = fs::remove_file(self.place.at("pid"));
            let next = open(&case, &step["again"], &self.place, &self.model, &self.env);
            let old = std::mem::replace(&mut self.pane, next);
            if step["beside"] == true {
                // It stays open until the case is over.
                std::mem::forget(old);
            }
            let begun = Instant::now();
            self.ready();
            if step["ms"].is_u64() && begun.elapsed() > Duration::from_millis(ms + 200) {
                self.fault(format!("it took letters after {} ms, not {ms}", begun.elapsed().as_millis() - 200));
            }
        } else {
            panic!("a step that nobody knows: {step}");
        }
    }

    fn shell(&mut self, script: &str, ms: u64, must: bool) {
        // A case may have taken the folder away.
        let work = Some(self.place.at("demo-repo")).filter(|work| work.is_dir());
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .current_dir(work.unwrap_or_else(|| self.place.at("")))
            .env_clear()
            .envs(self.env.clone())
            .env("PID", self.pid())
            .env("TTY", &self.pane.name)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("a shell");
        let end = Instant::now() + Duration::from_millis(ms);
        while child.try_wait().expect("its end").is_none() {
            if Instant::now() > end {
                let _ = child.kill();
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let done = child.wait_with_output().expect("its end");
        if must && !done.status.success() {
            self.fault(format!("not so: {script}\n{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr)));
        }
    }

    /// No answer is on its way and nothing is drawn any more.
    fn idle(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut since = Instant::now();
        while since.elapsed() < Duration::from_millis(450) {
            let drawn = self.pane.paper.lock().unwrap().last;
            if !self.model.idle() || drawn > since {
                since = Instant::now();
            }
            if Instant::now() > end {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn wants(&mut self) {
        if !self.why.is_empty() {
            return;
        }
        let want = self.case["want"].clone();
        self.idle(want["settle"].as_u64().unwrap_or(6_000));
        if want["sent"].is_array() {
            let (sent, must) = (self.model.sent(), list(&want["sent"]));
            if !same(&sent, &must) {
                self.fault(format!("sent {sent:?}, not {must:?}"));
            }
        }
        if let Some(left) = want["left"].as_str() {
            let before = self.model.asked.lock().unwrap().len();
            // A sign at the end shows where the text ends, blanks and all.
            let sign = if want["bare"] == true { "" } else { "|" };
            if !sign.is_empty() {
                self.pane.send(Instant::now(), b"|".to_vec());
                thread::sleep(Duration::from_millis(400));
            }
            self.pane.send(Instant::now(), b"\r".to_vec());
            let model = self.model.clone();
            self.pane.until(4_000, |_| model.asked.lock().unwrap().len() > before);
            self.idle(4_000);
            let (last, must) = (self.model.sent().pop().unwrap_or_default(), format!("{left}{sign}"));
            if last.trim_end() != must.trim_end() {
                self.fault(format!("in the line stood {last:?}, not {must:?}"));
            }
        }
        let (all, raw) = {
            let paper = self.pane.paper.lock().unwrap();
            (paper.term.lines(), String::from_utf8_lossy(&paper.raw).into_owned())
        };
        let shown = close_up(&all.join(""));
        let requests: String = self.model.asked.lock().unwrap().iter().map(|a| a.body.to_string() + "\n").collect();
        let line = all.join("\n");
        let screen = self.pane.paper.lock().unwrap().term.screen().join("\n");
        let others = self.model.other.lock().unwrap().join("\n");
        for (name, place, tight) in [("shows", &shown, true), ("line", &line, false), ("screen", &screen, false), ("raw", &raw, false), ("asked_with", &requests, false), ("other", &others, false)] {
            for text in list(&want[name]) {
                let text = if tight { close_up(&text) } else { text };
                if !place.contains(&text) {
                    self.fault(format!("{name}: {text:?} is missing in:\n{}", if name == "raw" { place.escape_debug().to_string() } else { line.clone() }));
                }
            }
            for text in list(&want[format!("no_{name}")]) {
                let text = if tight { close_up(&text) } else { text };
                if place.contains(&text) {
                    self.fault(format!("{name}: {text:?} must not be there:\n{line}"));
                }
            }
        }
        // One of these words is enough: how it is said is not laid down.
        let any = list(&want["any"]);
        if !any.is_empty() && !any.iter().any(|text| shown.to_lowercase().contains(&close_up(&text.to_lowercase()))) {
            self.fault(format!("none of {any:?} stands in:\n{line}"));
        }
        if let Some(wanted) = want["color"].as_bool() {
            // `CSI 31 m`, `CSI 1 ; 38 ; 5 ; 7 m`: a colour of the text.
            let color = raw.split("\x1b[").filter_map(|rest| rest.split_once('m')).any(|(codes, _)| {
                codes.split(';').any(|code| matches!(code.parse(), Ok(30..=38 | 90..=97)))
            });
            if color != wanted {
                self.why.push(format!("colour: {color}, not {wanted}"));
            }
        }
        for start in list(&want["no_row_begins"]) {
            if let Some(row) = screen.lines().find(|row| row.trim_start().starts_with(&start)) {
                self.why.push(format!("a row begins with {start:?}: {row:?}"));
            }
        }
        if let Some(most) = want["most_bytes"].as_u64() {
            let bytes = self.model.asked.lock().unwrap().last().map_or(0, |a| a.body.to_string().len() as u64);
            if bytes > most {
                self.fault(format!("the last request has {bytes} bytes, not at most {most}"));
            }
        }
        for (text, most) in want["times"].as_object().into_iter().flatten() {
            let n = shown.matches(&close_up(text)).count() as u64;
            if Some(n) != most.as_u64() {
                self.fault(format!("{text:?} stands there {n} times, not {most}:\n{line}"));
            }
        }
        if let Some(n) = want["words"].as_u64() {
            let words: Vec<usize> = shown.split("word").skip(1).filter_map(|w| w.get(..4)?.parse().ok()).collect();
            let must: Vec<usize> = (0..n as usize).collect();
            if words != must {
                let lost: Vec<&usize> = must.iter().filter(|n| !words.contains(n)).collect();
                self.fault(format!("{} words, {} lost, first {:?}:\n{line}", words.len(), lost.len(), lost.first()));
            }
        }
        if let Some(file) = std::env::var_os("EVA_RIG_SEE") {
            // For the one who writes a case: what the model was asked, and the window at the end.
            let others = self.model.other.lock().unwrap().join("\n");
            let _ = fs::write(file, format!("{requests}\n{others}\n{}\n{line}\n{}\n", self.place.text("called"), raw.escape_debug()));
        }
        let last = self.model.sent().pop().unwrap_or_default();
        for text in list(&want["last_has"]).iter().filter(|text| !last.contains(*text)) {
            self.why.push(format!("{text:?} is missing in the last message {last:?}"));
        }
        for mode in list(&want["on"]) {
            if self.pane.paper.lock().unwrap().term.modes.get(&mode) != Some(&true) {
                self.fault(format!("mode {mode} is off"));
            }
        }
        let count = self.model.asked.lock().unwrap().len() as u64;
        if let Some(most) = want["requests"].as_array().filter(|m| !(m[0].as_u64().unwrap()..=m[1].as_u64().unwrap()).contains(&count)) {
            self.fault(format!("{count} requests, not {most:?}"));
        }
        if let Some(code) = want["exit"].as_u64() {
            if !line.contains(&format!("[exit {code}]")) {
                self.fault(format!("another end code than {code}:\n{line}"));
            }
        }
        if want["clean"] == true {
            self.clean();
        }
        if let Some(script) = want["sh"].as_str() {
            self.shell(script, 10_000, true);
        }
        if let Some(why) = want["model"].as_str() {
            self.gaps(why);
        }
        self.unheard(&want);
    }

    /// The terminal is as it was before.
    fn clean(&mut self) {
        let paper = self.pane.paper.lock().unwrap();
        let term = &paper.term;
        let mut left: Vec<String> = Vec::new();
        for (mode, usual) in [("2004", false), ("25", true), ("1049", false), ("2026", false), ("1000", false), ("1002", false), ("1003", false), ("1006", false)] {
            if term.modes.get(mode).is_some_and(|on| *on != usual) {
                left.push(format!("mode {mode} was left {}", if usual { "off" } else { "on" }));
            }
        }
        if term.key_modes != 0 {
            left.push(format!("{} key modes were left on", term.key_modes));
        }
        if !term.style.is_empty() {
            left.push(format!("the style {:?} goes on", term.style));
        }
        drop(paper);
        if self.pane.raw_mode() {
            left.push("the terminal still takes keys raw".into());
        }
        self.why.extend(left);
    }

    /// `2>=3000`: between the second request and the one before it lie at least 3000 ms.
    fn gaps(&mut self, rule: &str) {
        let (n, ms) = rule.split_once(">=").expect("a rule");
        let (n, ms) = (n.parse::<usize>().expect("a number"), ms.parse::<u128>().expect("ms"));
        let asked = self.model.asked.lock().unwrap();
        let gap = asked.get(n - 1).map(|a| (a.at - asked[n - 2].at).as_millis());
        drop(asked);
        if gap.is_none_or(|gap| gap < ms) {
            self.fault(format!("request {n} came after {gap:?} ms, not {ms}"));
        }
    }

    /// Programs of this computer that were called, or that must not have been.
    fn unheard(&mut self, want: &Value) {
        let called = self.place.text("called");
        for name in list(&want["called"]) {
            if !called.contains(&name) {
                self.fault(format!("{name:?} was not called: {called:?}"));
            }
        }
        for name in list(&want["not_called"]) {
            if called.contains(&name) {
                self.fault(format!("{name:?} was called: {called:?}"));
            }
        }
    }

    fn end(&mut self) {
        let pid = self.pid();
        if !pid.is_empty() {
            let _ = Command::new("/bin/kill").args(["-9", &pid]).stderr(Stdio::null()).status();
        }
    }
}

/// The same messages, whatever stands behind the last letter.
fn same(sent: &[String], must: &[String]) -> bool {
    sent.len() == must.len() && sent.iter().zip(must).all(|(a, b)| a.trim_end() == b.trim_end())
}

use super::*;
use std::fs;

struct Home(PathBuf);

impl Env for Home {
    fn home_dir(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
    fn data_dir(&self) -> Option<PathBuf> {
        Some(self.0.join("eva"))
    }
    fn var(&self, _: &str) -> Option<String> {
        None
    }
}

/// A made-up computer: its programs, what they have open and its tmux.
struct Computer {
    _folder: tempfile::TempDir,
    home: Home,
    seen: Seen,
}

const START: &str = "Mon Jan 12 03:04:05 2026";

impl Computer {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = Home(folder.path().canonicalize().unwrap());
        Self { _folder: folder, home, seen: Seen::default() }
    }

    fn runs(&mut self, pid: u32, parent: u32, tty: &str, exe: &str) {
        let line = format!("{pid} {parent} 600 {pid} {pid} {tty} 0.0 1024 {START} {exe}");
        self.seen.table.insert(pid, Process::parse(&line, 600).unwrap());
    }

    fn works_in(&mut self, pid: u32, folder: &str) {
        self.seen.open.entry(pid).or_default().folder = Some(self.home.0.join(folder));
    }

    fn writes(&self, file: &str, text: &str) -> PathBuf {
        let file = self.home.0.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }

    fn has_open(&mut self, pid: u32, file: &str, text: &str) {
        let file = self.writes(file, text);
        self.seen.open.entry(pid).or_default().files.push(file);
    }

    fn agents(&self) -> Vec<Agent> {
        agents(&self.seen, &self.home)
    }

    fn lines(&self) -> Vec<OtherLine> {
        self.agents().into_iter().map(|a| a.line).collect()
    }
}

fn omp(title: &str) -> String {
    format!("{{\"type\":\"title\",\"title\":\"{title}\"}}\n{{\"type\":\"session\",\"id\":\"s\"}}\n")
}

#[test]
fn two_agents_in_one_folder_stay_apart_by_session_and_title() {
    let mut c = Computer::new();
    // Each runs in a shell of its tmux pane, as when a person types its name there.
    for (shell, pid, tty) in [(10, 11, "pts/1"), (20, 21, "pts/2")] {
        c.runs(shell, 1, tty, "bash");
        c.runs(pid, shell, tty, "/opt/bin/omp");
        c.works_in(pid, "work/demo-repo");
    }
    c.has_open(11, ".omp/agent/sessions/-demo/a.jsonl", &omp("Fix the login"));
    c.has_open(21, ".omp/agent/sessions/-demo/b.jsonl", &omp("Read the reviews"));
    // The second one is scrolled back, so its text cannot be read. Its session is known all the same.
    c.seen.add_panes("5|%1|10|/dev/pts/1|omp|0|0|0|0|0|login\n5|%2|20|/dev/pts/2|omp|0|1|0|0|0|re|view\n");

    let lines = c.lines();
    let line = |title: &str| lines.iter().find(|l| l.title == title).unwrap();
    let (login, review) = (line("Fix the login"), line("Read the reviews"));
    assert_ne!(login.id, review.id);
    for line in [login, review] {
        assert_eq!((line.program.as_str(), line.project.as_str()), ("OMP", "demo-repo"));
        assert!(!line.service && line.last_wrote.as_deref().is_some_and(|t| t.ends_with('Z')));
    }
    assert_eq!((login.session.as_deref(), login.screen), (Some("login"), true));
    assert_eq!((review.session.as_deref(), review.screen), (Some("re|view"), false));
    assert_eq!(c.agents().iter().filter(|a| a.pane.is_some()).count(), 1);
}

#[test]
fn a_service_is_one_line_and_not_an_agent() {
    let mut c = Computer::new();
    for pid in [30, 31, 32] {
        c.runs(pid, 1, "?", "hermes");
        c.works_in(pid, "private");
    }
    // The same program in a terminal is somebody's conversation.
    c.runs(33, 1, "pts/3", "hermes");
    // Helpers of an app that nobody talks to.
    c.runs(34, 1, "??", "codex");
    c.runs(35, 1, "?", "claude");
    let lines = c.lines();
    assert_eq!(lines.iter().map(|l| (l.program.as_str(), l.service)).collect::<Vec<_>>(), [("Hermes", false), ("Hermes", true)]);
    assert_eq!((lines[1].project.as_str(), lines[1].title.as_str(), lines[1].screen), ("", "", false));
}

#[test]
fn what_eva_or_another_agent_started_is_not_listed() {
    let mut c = Computer::new();
    c.runs(40, 1, "?", "/opt/bin/eva-d");
    c.runs(41, 40, "pts/4", "omp");
    c.runs(42, 41, "pts/4", "claude");
    c.runs(43, 1, "pts/5", "agy");
    c.runs(44, 43, "pts/5", "bash");
    c.runs(45, 44, "pts/5", "codex");
    // Whatever the program of this Eva is called.
    c.runs(std::process::id(), 1, "?", "eva-test");
    c.runs(46, std::process::id(), "pts/6", "omp");
    assert_eq!(c.lines().iter().map(|l| l.program.as_str()).collect::<Vec<_>>(), ["Antigravity"]);
}

#[test]
fn an_agent_without_a_terminal_is_shown_when_it_has_a_conversation_open() {
    let mut c = Computer::new();
    c.runs(50, 1, "?", "omp");
    c.has_open(50, ".omp/agent/sessions/-demo/a.jsonl", &omp("Nightly check"));
    // The file of a helper lies deeper, and a file elsewhere says nothing.
    c.runs(51, 1, "?", "omp");
    c.has_open(51, ".omp/agent/sessions/-demo/a/helper.jsonl", &omp("Helper"));
    c.has_open(51, "notes/one/two.jsonl", &omp("Notes"));
    let lines = c.lines();
    assert_eq!(lines.len(), 1);
    assert_eq!((lines[0].title.as_str(), lines[0].session.as_deref(), lines[0].screen), ("Nightly check", None, false));
}

#[test]
fn codex_and_pi_get_the_first_question_as_a_title() {
    let mut c = Computer::new();
    c.runs(60, 1, "pts/1", "codex");
    c.has_open(60, ".codex/sessions/2026/01/12/rollout-a.jsonl", concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"source\":\"cli\"}}\n",
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"developer\",\"content\":[{\"text\":\"Rules\"}]}}\n",
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"# AGENTS.md\"},{\"text\":\"<environment>\"}]}}\n",
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Tidy\\nthe tests\"}]}}\n",
    ));
    c.has_open(60, ".codex/sessions/2026/01/12/rollout-b.jsonl", concat!(
        "{\"type\":\"session_meta\",\"payload\":{\"source\":{\"subagent\":\"review\"}}}\n",
        "{\"type\":\"response_item\",\"payload\":{\"type\":\"message\",\"role\":\"user\",\"content\":[{\"text\":\"Helper\"}]}}\n",
    ));
    c.runs(61, 1, "pts/2", "pi");
    c.has_open(61, ".pi/agent/sessions/-demo/a.jsonl", concat!(
        "{\"type\":\"session\",\"id\":\"s\"}\n",
        "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"Count the files\"}}\n",
    ));
    let mut found: Vec<_> = c.lines().into_iter().map(|l| (l.program, l.title)).collect();
    found.sort();
    assert_eq!(found, [("Codex".into(), "Tidy the tests".into()), ("Pi".into(), "Count the files".to_string())]);
}

#[test]
fn claude_code_is_found_by_its_own_note_and_never_by_an_old_one() {
    let mut c = Computer::new();
    c.runs(70, 1, "ttys001", "claude");
    let said = |text: &str, meta: bool| format!("{{\"type\":\"user\",\"isMeta\":{meta},\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}\n");
    let asked = said("Caveat: not from the person", true) + &said("Write the changelog", false);
    c.writes(".claude/projects/-demo/one.jsonl", &asked);
    let begun = started(START).unwrap() * 1000;
    let note = |at: i64, more: &str| format!("{{\"pid\":70,\"sessionId\":\"one\",\"startedAt\":{at}{more}}}");
    let title = |c: &Computer| c.lines()[0].title.clone();

    c.writes(".claude/sessions/70.json", &note(begun + 900, ",\"name\":\"demo-1\""));
    assert_eq!(title(&c), "Write the changelog");
    assert!(c.lines()[0].last_wrote.is_some());
    let names = "{\"type\":\"ai-title\",\"aiTitle\":\"Changelog\"}\n{\"type\":\"ai-title\",\"aiTitle\":\"Changelog of May\"}\n{\"aiTitle\":\"Cut o";
    c.writes(".claude/projects/-demo/one.jsonl", &(asked + names));
    assert_eq!(title(&c), "Changelog of May");
    c.writes(".claude/sessions/70.json", &note(begun, ",\"name\":\"Release\",\"nameSource\":\"user\""));
    assert_eq!(title(&c), "Release");
    c.writes(".claude/sessions/70.json", &note(begun - 86_400_000, ""));
    assert_eq!(title(&c), "");
    c.writes(".claude/sessions/70.json", &note(begun, "").replace("\"one\"", "\"../../secret\""));
    assert_eq!(title(&c), "");
}

#[test]
fn the_name_of_the_home_folder_is_not_told() {
    let mut c = Computer::new();
    c.runs(80, 1, "pts/1", "freehand");
    c.works_in(80, "");
    assert_eq!(c.lines()[0].project, "home folder");
    c.seen.open.clear();
    assert_eq!(c.lines()[0].project, "");
}

#[test]
#[cfg_attr(windows, ignore = "Windows has no lsof")]
fn the_list_of_open_files_keeps_folders_and_histories_apart() {
    let open = read_open(b"p7\0\nfcwd\0n/home/user/demo-repo\0\nf3\0n/dev/null\0\nf12\0n/home/user/a.jsonl\0\np8\0\nfcwd\0n/home/user\0\n");
    assert_eq!(open[&7], Open { folder: Some("/home/user/demo-repo".into()), files: vec!["/home/user/a.jsonl".into()] });
    assert_eq!(open[&8], Open { folder: Some("/home/user".into()), files: Vec::new() });
}

#[tokio::test]
async fn only_an_id_from_the_list_is_looked_for() {
    for id in ["", "%7", "../../etc/passwd", "0123456789abcdeg", "0123456789abcdef"] {
        assert_eq!(screen_of(id).await, None);
    }
    assert!(others().await.is_empty(), "a test sees nothing of this computer");
}

/// One of the two programs does not exist, as when one ends in the meantime.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_working_folder_of_a_real_program_is_found() {
    let open = open_files(&[std::process::id(), u32::MAX - 1]).await;
    let folder = open[&std::process::id()].folder.clone().unwrap();
    assert_eq!(folder.canonicalize().unwrap(), std::env::current_dir().unwrap().canonicalize().unwrap());
}

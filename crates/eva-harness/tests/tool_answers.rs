//! What the six built-in tools answer, in the right and in the wrong use. Every answer has to
//! tell a model that knows nothing else what to do next.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eva_harness::tools::{
    EditFileTool, ListDirTool, ReadFileTool, RunCommandTool, SearchFilesTool, WriteFileTool,
};
use eva_harness::{
    tool_finish_phrase, ApprovalGate, ContextBudget, FinishReason, Harness, HarnessConfig,
    HarnessError, HarnessTuning, Message, Model, ModelReply, Session, Tool, ToolCall, ToolContext,
    ToolOutput, ToolSecretHook, ToolSpec, Workspace,
};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-tools-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }

    fn with(self, name: &str, content: impl AsRef<[u8]>) -> Self {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        self
    }

    fn call(&self, tool: &dyn Tool, args: Value) -> ToolOutput {
        self.call_with(tool, args, |_| {})
    }

    fn call_with(&self, tool: &dyn Tool, args: Value, set: impl FnOnce(&mut ToolContext)) -> ToolOutput {
        let workspace = Workspace::new(&self.0).unwrap();
        let cancel = AtomicBool::new(false);
        let mut ctx = ToolContext::new(&workspace, &cancel);
        set(&mut ctx);
        tool.run(args, &ctx)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sh(script: &str) -> Value {
    json!({"program": "sh", "args": ["-c", script]})
}

// run_command

#[cfg(unix)]
#[test]
fn a_long_log_keeps_its_end_and_what_went_to_stderr() {
    let dir = Folder::new();
    let script = "i=0; while [ $i -lt 4000 ]; do i=$((i+1)); echo \"compiling part $i\"; done; echo 'the disk is full' >&2; echo 'test result: FAILED'; exit 3";
    let out = dir.call_with(&RunCommandTool, sh(script), |ctx| ctx.output_limit = 4000);
    assert!(out.is_error);
    assert_eq!(out.summary, "exit 3");
    assert!(out.content.starts_with("exit status: 3\ncompiling part 1\n"), "{}", out.content);
    assert!(out.content.contains("test result: FAILED\n[stderr]\nthe disk is full\n"), "{}", out.content);
    assert!(out.content.contains(" bytes) left out here]\n"), "{}", out.content);
    assert!(out.content.len() < 4100, "{}", out.content.len());
}

#[cfg(unix)]
#[test]
fn a_long_error_text_leaves_room_for_the_output_and_the_other_way_round() {
    let dir = Folder::new();
    let many = |to: &str| format!("i=0; while [ $i -lt 3000 ]; do i=$((i+1)); echo \"row $i\" {to}; done;");
    let out = dir.call_with(&RunCommandTool, sh(&format!("{} echo 'one line of output'", many(">&2"))), |ctx| ctx.output_limit = 2000);
    assert!(out.content.contains("one line of output\n[stderr]\nrow 1\n") && out.content.contains("row 3000"), "{}", out.content);
    let out = dir.call_with(&RunCommandTool, sh(&format!("{0} {1}", many(""), many(">&2"))), |ctx| ctx.output_limit = 2000);
    assert_eq!(out.content.matches("row 3000\n").count(), 2, "{}", out.content);
    assert_eq!(out.content.matches("row 1\n").count(), 2, "{}", out.content);
    assert!(out.content.len() < 2100, "{}", out.content.len());
}

#[cfg(unix)]
#[test]
fn a_command_that_leaves_a_program_running_returns_and_says_so() {
    let dir = Folder::new();
    let start = Instant::now();
    let out = dir.call_with(&RunCommandTool, sh("echo ready; sleep 30 & exit 0"), |ctx| {
        ctx.command_timeout = Duration::from_secs(20);
    });
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    assert!(!out.is_error, "the command itself went well: {}", out.content);
    assert!(out.content.starts_with("exit status: 0\nready\n"), "{}", out.content);
    assert!(out.content.contains("is still running"), "{}", out.content);
    // What the answer says to call stops it.
    let from = out.content.find("{\"program\"").expect("a call to copy");
    let to = from + out.content[from..].find('}').unwrap() + 1;
    let stop = dir.call(&RunCommandTool, serde_json::from_str(&out.content[from..to]).unwrap());
    assert!(!stop.is_error, "{}", stop.content);
}

#[cfg(unix)]
#[test]
fn a_program_that_closed_its_output_is_not_waited_for() {
    let dir = Folder::new();
    let start = Instant::now();
    let out = dir.call(&RunCommandTool, sh("sleep 3 >/dev/null 2>&1 & echo started"));
    assert!(start.elapsed() < Duration::from_millis(1500), "{:?}", start.elapsed());
    assert_eq!(out.content, "exit status: 0\nstarted\n");
}

#[cfg(unix)]
#[test]
fn a_program_that_left_its_group_gets_no_stop_call_that_cannot_work() {
    let dir = Folder::new();
    let alone = "perl -MPOSIX -e 'POSIX::setsid(); print qq(up\\n); $|=1; sleep 6' &";
    for (script, timeout) in [(format!("{alone} exit 0"), 20), (format!("{alone} sleep 20"), 1)] {
        let out = dir.call_with(&RunCommandTool, sh(&script), |ctx| ctx.command_timeout = Duration::from_secs(timeout));
        assert!(out.content.contains("is still running"), "{}", out.content);
        assert!(!out.content.contains("-TERM"), "{}", out.content);
    }
}

#[test]
fn both_times_are_in_the_description_and_a_lowered_request_is_reported() {
    let schema = RunCommandTool.parameters_schema();
    let text = schema["properties"]["timeout_secs"]["description"].as_str().unwrap().to_string();
    assert!(text.contains("120") && text.contains("600"), "{text}");
    assert!(schema["properties"]["timeout_secs"].get("maximum").is_none(), "a longer time is lowered, not refused");

    let dir = Folder::new();
    #[cfg(windows)]
    let call = json!({"program": "cmd", "args": ["/C", "echo hi"], "timeout_secs": 3600});
    #[cfg(not(windows))]
    let call = json!({"program": "echo", "args": ["hi"], "timeout_secs": 3600});
    let out = dir.call_with(&RunCommandTool, call.clone(), |ctx| ctx.command_timeout_max = Duration::from_secs(300));
    assert!(!out.is_error);
    assert!(out.content.contains("timeout_secs was lowered from 3600 to 300"), "{}", out.content);
    let out = dir.call_with(&RunCommandTool, call, |ctx| ctx.command_timeout_max = Duration::from_secs(3600));
    assert!(!out.content.contains("lowered"), "{}", out.content);
    // An owner who writes a huge number means "no limit": the clock cannot count that far.
    let mut call = json!({"program": "echo", "args": ["hi"], "timeout_secs": u64::MAX});
    if cfg!(windows) {
        call = json!({"program": "cmd", "args": ["/C", "echo hi"], "timeout_secs": u64::MAX});
    }
    let out = dir.call_with(&RunCommandTool, call, |ctx| ctx.command_timeout_max = Duration::from_secs(u64::MAX));
    assert!(!out.is_error && out.content.contains("hi"), "{}", out.content);
}

#[cfg(unix)]
#[test]
fn a_command_that_runs_out_of_time_says_how_to_get_more() {
    let dir = Folder::new();
    let slow = sh("echo begun; sleep 20");
    let out = dir.call_with(&RunCommandTool, slow.clone(), |ctx| ctx.command_timeout = Duration::from_secs(1));
    assert_eq!(out.summary, "Stopped after 1 seconds");
    assert!(out.content.contains("timed out after 1s") && out.content.contains("begun"), "{}", out.content);
    assert!(out.content.contains("\"timeout_secs\"") && out.content.contains("600"), "{}", out.content);
    // The default never goes above what the owner allows, and then there is no more to ask for.
    let start = Instant::now();
    let out = dir.call_with(&RunCommandTool, slow, |ctx| ctx.command_timeout_max = Duration::from_secs(1));
    assert!(start.elapsed() < Duration::from_secs(8));
    assert!(out.content.contains("the most the owner allows"), "{}", out.content);
}

#[test]
fn a_program_that_cannot_start_says_what_to_call_instead() {
    let dir = Folder::new().with("tools/check.sh", "echo ok\n").with("notes.txt", "x");
    let answer = |args: Value| {
        let out = dir.call(&RunCommandTool, args);
        assert!(out.is_error, "{}", out.content);
        out.content
    };
    let missing = answer(json!({"program": "no-such-program-here"}));
    assert!(missing.contains("'no-such-program-here' is not installed"), "{missing}");
    assert!(missing.contains("Nothing ran"), "{missing}");

    let line = answer(json!({"program": "no-such-git status --short"}));
    assert!(line.contains(r#"{"program":"no-such-git","args":["status","--short"]}"#), "{line}");

    let spaces = answer(json!({"program": "no-such-git\n"}));
    assert!(spaces.contains(r#"{"program":"no-such-git","args":[]}"#), "{spaces}");

    let file = answer(json!({"program": "./tools/chek.sh"}));
    assert!(file.contains("'./tools/chek.sh' does not exist") && file.contains("check.sh"), "{file}");

    let cwd = answer(json!({"program": "echo", "cwd": "tool"}));
    assert!(cwd.contains("'tool' does not exist") && cwd.contains("tools/"), "{cwd}");
    let cwd = answer(json!({"program": "echo", "cwd": "notes.txt"}));
    assert!(cwd.contains("is not a folder"), "{cwd}");

    let cd = answer(json!({"program": "cd", "args": ["tools"]}));
    assert!(cd.contains("\"cwd\""), "{cd}");
    let source = answer(json!({"program": "source", "args": ["venv/bin/activate"]}));
    assert!(source.contains("source venv/bin/activate && COMMAND"), "{source}");
}

#[cfg(unix)]
#[test]
fn a_line_that_only_changes_its_own_shell_is_explained() {
    let dir = Folder::new().with("sub/set.sh", "MODE=fast\necho \"mode $MODE\"\n");
    let answer = |line: &str| dir.call(&RunCommandTool, json!({"program": "sh", "args": ["-c", line]})).content;
    assert!(answer("cd 'sub'").contains("Pass \"cwd\": \"sub\""));
    assert!(answer("export MODE=fast").contains("same line as the command that needs it: export MODE=fast && COMMAND"));
    for (line, printed) in [
        ("cd sub && ls", "set.sh"),
        ("export MODE=slow; echo $MODE", "slow"),
        (". ./sub/set.sh", "mode fast"),
        ("alias ls", "exit status"),
    ] {
        let text = answer(line);
        assert!(text.starts_with("exit status: ") && text.contains(printed), "{line}: {text}");
    }
}

#[cfg(unix)]
#[test]
fn a_call_that_is_offered_instead_can_work() {
    let dir = Folder::new().with("sub/notes.txt", "x");
    let answer = |args: Value| dir.call(&RunCommandTool, args).content;

    // Variables in front of a command are for a shell or for env.
    for args in [
        json!({"program": "MODE=fast no-such-tool --all"}),
        json!({"program": "MODE=fast", "args": ["no-such-tool", "--all"]}),
    ] {
        let text = answer(args);
        assert!(text.contains(r#"{"program":"env","args":["MODE=fast","no-such-tool","--all"]}"#), "{text}");
    }
    // Without a command, env would print every variable of this computer.
    let text = answer(json!({"program": "MODE=fast"}));
    assert!(text.contains(r#"{"program":"env","args":["MODE=fast","COMMAND"]}"#), "{text}");
    let text = answer(json!({"program": "no-such-tool | sort", "args": ["my file.txt"]}));
    assert!(text.contains(r#""no-such-tool | sort 'my file.txt'""#), "{text}");

    // The path of a program is named as it was given, wherever the call started.
    let inside = dir.path().join("sub/run.sh").display().to_string();
    for program in ["/no/such/folder/tool", &inside] {
        for cwd in [".", "sub", ""] {
            let text = answer(json!({"program": program, "cwd": cwd}));
            assert_eq!(text, format!("Nothing ran: '{program}' does not exist."));
        }
    }
    let text = answer(json!({"program": "./note.txt", "cwd": "./sub/"}));
    assert!(text.contains("'sub/./note.txt' does not exist") && text.contains("notes.txt"), "{text}");
}

#[cfg(unix)]
#[test]
fn a_separator_as_an_argument_is_not_taken_for_a_shell_when_the_command_went_well() {
    let dir = Folder::new().with("a.txt", "one;two|three\n");
    for (args, printed) in [(["-d", ";", "-f1", "a.txt"], "one"), (["-d", "|", "-f2", "a.txt"], "three")] {
        let out = dir.call(&RunCommandTool, json!({"program": "cut", "args": args}));
        assert_eq!(out.content, format!("exit status: 0\n{printed}\n"));
    }
    let out = dir.call(&RunCommandTool, json!({"program": "ls", "args": ["a.txt", "|", "sort"]}));
    assert!(out.is_error && out.content.contains("ls a.txt | sort"), "{}", out.content);
}

#[cfg(unix)]
#[test]
fn a_script_that_is_not_executable_names_its_interpreter() {
    let dir = Folder::new().with("tools/check.sh", "echo ok\n").with("tools/run.py", "print(1)\n");
    let out = dir.call(&RunCommandTool, json!({"program": "tools/check.sh", "args": ["-v"]}));
    assert!(out.content.contains(r#"{"program":"sh","args":["tools/check.sh","-v"]}"#), "{}", out.content);
    let out = dir.call(&RunCommandTool, json!({"program": "tools/run.py"}));
    assert!(out.content.contains(r#"{"program":"python3","args":["tools/run.py"]}"#), "{}", out.content);
    let out = dir.call(&RunCommandTool, json!({"program": "./tools"}));
    assert!(out.content.contains("is a folder"), "{}", out.content);
}

#[cfg(unix)]
#[test]
fn shell_syntax_in_the_arguments_is_explained_also_when_the_command_went_well() {
    let dir = Folder::new();
    let out = dir.call(&RunCommandTool, json!({"program": "echo", "args": ["hi", ">", "out.txt"]}));
    assert!(!out.is_error);
    assert!(out.content.starts_with("exit status: 0\nhi > out.txt\n"), "{}", out.content);
    assert!(out.content.contains(r#"{"program":"sh","args":["-c","echo hi > out.txt"]}"#), "{}", out.content);

    let out = dir.call(&RunCommandTool, json!({"program": "echo", "args": ["$HOME"]}));
    assert!(out.content.contains("'$HOME'") && out.content.contains("\"sh\""), "{}", out.content);

    for plain in [
        json!({"program": "echo", "args": ["a > b", "x=1", "{print $1}", "->"]}),
        json!({"program": "find", "args": [".", "-name", "x", "-exec", "echo", "{}", ";"]}),
        json!({"program": "sh", "args": ["-c", "echo $HOME | cat", ">"]}),
    ] {
        let out = dir.call(&RunCommandTool, plain);
        assert!(!out.content.contains("[eva:"), "{}", out.content);
    }
    assert!(!dir.path().join("out.txt").exists());
}

// search_files

/// Runs the named test of this program again in a process of its own, because the fault it looks
/// for ends the whole process.
#[cfg(unix)]
fn in_own_process(test: &str) -> bool {
    if std::env::var_os("EVA_TEST_CHILD").is_some() {
        return true;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("EVA_TEST_CHILD", "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{}: {}", run.status, &text[text.len().saturating_sub(600)..]);
    false
}

#[cfg(unix)]
#[test]
fn code_and_patterns_in_the_arguments_are_not_taken_for_wildcards() {
    let dir = Folder::new().with("a.txt", "one\n");
    let note = "wildcards are not expanded";
    let fails = |args: Value| {
        let out = dir.call(&RunCommandTool, args);
        assert!(out.is_error, "{}", out.content);
        out.content
    };
    for args in [
        json!({"program": "python3", "args": ["-c", "rows = [1]\nprint(rows[0] * 2)\nraise SystemExit(1)"]}),
        json!({"program": "grep", "args": ["^two[0-9]$", "missing.txt"]}),
        json!({"program": "grep", "args": ["t(w)?o", "missing.txt"]}),
    ] {
        let content = fails(args);
        assert!(!content.contains(note), "{content}");
    }
    for args in [
        json!({"program": "grep", "args": ["^two[0-9]$", "a.txt"]}),
        json!({"program": "grep", "args": ["t(w)?o", "a.txt"]}),
    ] {
        let out = dir.call(&RunCommandTool, args);
        assert!(!out.is_error && out.summary == "nothing found", "{out:?}");
        assert!(!out.content.contains(note), "{}", out.content);
    }
    for name in ["*.md", "docs/*.md", "file?.txt", "file[12].txt"] {
        let content = fails(json!({"program": "ls", "args": [name]}));
        assert!(content.contains(note), "{content}");
    }
}

#[cfg(unix)]
#[test]
fn a_link_that_leads_back_does_not_end_the_search_or_count_twice() {
    if !in_own_process("a_link_that_leads_back_does_not_end_the_search_or_count_twice") {
        return;
    }
    use std::os::unix::fs::symlink;
    let dir = Folder::new().with("src/a.txt", "needle\n").with("src/deep/b.txt", "needle\n");
    symlink(".", dir.path().join("current")).unwrap();
    symlink("../..", dir.path().join("src/deep/up")).unwrap();
    symlink("a.txt", dir.path().join("src/same.txt")).unwrap();
    symlink("src", dir.path().join("source")).unwrap();
    symlink("nowhere", dir.path().join("broken")).unwrap();
    symlink("/etc", dir.path().join("outside")).unwrap();
    let out = dir.call(&SearchFilesTool, json!({"query": "needle"}));
    assert_eq!(
        out.content,
        "src/a.txt:1: needle\nsrc/deep/b.txt:1: needle\nFound 2 matches across 2 files (all shown)."
    );
    // A link to a folder around the one that is searched adds nothing from it.
    let out = dir.call(&SearchFilesTool, json!({"query": "needle", "path": "src/deep"}));
    assert_eq!(out.content, "src/deep/b.txt:1: needle\nFound 1 match across 1 file (all shown).");
}

#[test]
fn folders_with_build_output_are_named_and_searched_only_on_request() {
    let dir = Folder::new()
        .with("src/main.rs", "needle\n")
        .with("target/debug/out.d", "needle\n")
        .with("web/node_modules/lib/index.js", "needle\n")
        .with(".git/config", "needle\n")
        .with(".gitignore", "# made by the build\n/dist/\n*.log\nweb/out\n!keep\ncache\n")
        .with("dist/app.js", "needle\n")
        .with("src/dist/app.js", "needle\n")
        .with("web/out/page.html", "needle\n")
        .with("web/cache/x.txt", "needle\n")
        .with("web/app.js", "needle\n");
    let out = dir.call(&SearchFilesTool, json!({"query": "needle"}));
    let (found, note) = out.content.split_once("\n[eva: ").expect("a note about the folders");
    assert_eq!(
        found,
        "src/dist/app.js:1: needle\nsrc/main.rs:1: needle\nweb/app.js:1: needle\nFound 3 matches across 3 files (all shown)."
    );
    for folder in ["dist", "target", "web/cache"] {
        assert!(note.contains(folder), "{note}");
    }
    assert!(note.contains("and 2 more") && note.contains("\"path\""), "{note}");
    assert!(!note.contains(".git"), "{note}");

    for (path, count) in [("dist", 1), ("web/node_modules/lib", 1), ("target", 1), (".git", 1), ("web", 1)] {
        let out = dir.call(&SearchFilesTool, json!({"query": "needle", "path": path}));
        assert_eq!(out.summary, format!("found {count} match(es)"), "{path}: {}", out.content);
    }
}

#[test]
fn a_search_without_a_match_says_what_may_be_wrong_with_it() {
    let dir = Folder::new()
        .with("notes.txt", "one\nThe Needle is here\n")
        .with("main.rs", "fn run_all() {}\n")
        .with("logo.png", b"\x89PNG\r\n\x1a\n\0\0needle")
        .with("old.txt", b"caf\xe9 au lait\n")
        .with("de.txt", "\u{dc}ber uns\n");
    let search = |query: &str| dir.call(&SearchFilesTool, json!({"query": query})).content;

    let other_case = search("the needle");
    assert!(other_case.starts_with("No matches found."), "{other_case}");
    assert!(other_case.contains("\n[eva: "), "{other_case}");
    assert!(other_case.contains("letter case") && other_case.contains("notes.txt:2: The Needle is here"), "{other_case}");

    assert!(search("\u{fc}ber uns").contains("de.txt:1: \u{dc}ber uns"), "{}", search("\u{fc}ber uns"));

    let pattern = search("fn .*_all");
    assert!(pattern.contains("plain text, not a pattern") && pattern.contains("'_all'"), "{pattern}");
    assert!(!search("no such words").contains("pattern"));
    assert!(search("one\nThe").contains("one line of the query"), "{}", search("one\nThe"));

    // Text in an older encoding is searched; a picture is not, and that is said.
    assert!(search("au lait").starts_with("old.txt:1: caf"), "{}", search("au lait"));
    assert!(search("needle").contains("1 file that is not text"), "{}", search("needle"));
    assert!(dir.call(&SearchFilesTool, json!({"query": "x", "path": "logo.png"})).is_error);
}

#[test]
fn a_line_that_was_copied_with_its_end_is_found() {
    let dir = Folder::new().with("a.txt", "one\nneedle\ntwo\n");
    for query in ["needle\n", "needle\r\n"] {
        assert_eq!(dir.call(&SearchFilesTool, json!({"query": query})).summary, "found 1 match(es)");
    }
    assert!(dir.call(&SearchFilesTool, json!({"query": "\n"})).is_error);
}

#[test]
fn text_in_utf_16_is_found_like_the_answer_of_read_file_says() {
    let text = "one\r\nthe needle 東京\r\n";
    let little: Vec<u8> = [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> = [0xfeff].into_iter().chain(text.encode_utf16()).flat_map(u16::to_be_bytes).collect();
    let dir = Folder::new().with("big.txt", big).with("little.txt", little);
    let read = dir.call(&ReadFileTool, json!({"path": "little.txt"}));
    assert!(read.is_error && read.content.contains("search_files still finds lines in it"), "{}", read.content);
    let out = dir.call(&SearchFilesTool, json!({"query": "needle"}));
    assert!(out.content.starts_with("big.txt:2: the needle 東京\nlittle.txt:2: the needle 東京\n"), "{}", out.content);
}

#[cfg(unix)]
#[test]
fn a_gitignore_that_is_a_link_is_not_followed() {
    use std::os::unix::fs::symlink;
    let outside = Folder::new().with("names", "src\n");
    let dir = Folder::new().with("src/a.txt", "needle\n");
    symlink(outside.path().join("names"), dir.path().join(".gitignore")).unwrap();
    let out = dir.call(&SearchFilesTool, json!({"query": "needle"}));
    assert!(out.content.starts_with("src/a.txt:1: needle\n"), "{}", out.content);
}

#[test]
fn a_long_line_is_cut_around_the_match() {
    let line = format!("{} token=\"needle-東京\" {}", "東 left".repeat(400), "right 🦊 ".repeat(400));
    let dir = Folder::new().with("bundle.js", &line);
    let out = dir.call(&SearchFilesTool, json!({"query": "needle"}));
    let shown = out.content.lines().next().unwrap();
    assert!(shown.chars().count() < 320, "{}", shown.chars().count());
    assert!(shown.starts_with("bundle.js:1: ...") && shown.ends_with("..."), "{shown}");
    assert!(shown.contains("token=\"needle-東京\" right"), "{shown}");
}

#[test]
fn a_search_stops_when_the_person_stops_it() {
    let dir = Folder::new().with("a.txt", "needle");
    let workspace = Workspace::new(dir.path()).unwrap();
    let cancel = AtomicBool::new(true);
    let out = SearchFilesTool.run(json!({"query": "needle"}), &ToolContext::new(&workspace, &cancel));
    assert!(out.is_error && out.content.contains("stopped"), "{}", out.content);
}

// list_dir

#[test]
fn a_very_large_folder_is_listed_in_part_with_its_count_and_folders_first() {
    let mut dir = Folder::new().with("zz-last/inside.txt", "x");
    for n in 0..1500 {
        dir = dir.with(&format!("part-{n:04}.json"), "");
    }
    let out = dir.call(&ListDirTool, json!({}));
    let (names, note) = out.content.split_once("\n[eva: ").expect("a note");
    assert!(names.starts_with("zz-last/\npart-0000.json\n"), "{}", &names[..60]);
    let shown = names.lines().count();
    assert!((100..1000).contains(&shown), "{shown}");
    assert!(note.starts_with(&format!("{shown} of 1501 entries shown")), "{note}");
    assert_eq!(out.summary, "listed 1501 entries in .");
    let shown_to_the_person = tool_finish_phrase("list_dir", &json!({}), &out);
    assert!(shown_to_the_person.contains("1501"), "{shown_to_the_person}");
    assert!(out.content.len() <= 8 * 1024 + 200, "{}", out.content.len());

    let small = Folder::new().with("b.txt", "").with("a/x", "");
    assert_eq!(small.call(&ListDirTool, json!({})).content, "a/\nb.txt");
}

#[test]
fn a_large_folder_without_folders_is_not_told_to_open_one() {
    let mut dir = Folder::new();
    for n in 0..300 {
        dir = dir.with(&format!("part-{n:04}.json"), "");
    }
    let out = dir.call_with(&ListDirTool, json!({}), |ctx| ctx.output_limit = 1000);
    let note = out.content.lines().last().unwrap();
    assert!(note.contains("of 300 entries shown") && !note.contains("folder"), "{note}");
    let last_shown = out.content.lines().rev().nth(1).unwrap();
    assert!(note.contains(last_shown), "{note}");
}

// paths

#[cfg(unix)]
#[test]
fn a_folder_that_may_not_be_opened_is_not_called_empty() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Folder::new().with("private/x.txt", "x");
    let private = dir.path().join("private");
    let allow = |mode: u32| std::fs::set_permissions(&private, std::fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    if std::fs::read_dir(&private).is_ok() {
        return allow(0o700); // The tests run as root.
    }
    let closed = dir.call(&ReadFileTool, json!({"path": "private/x.txt"})).content;
    allow(0o100);
    let no_list = dir.call(&ReadFileTool, json!({"path": "private/y.txt"})).content;
    allow(0o700);
    assert!(closed.contains("ermission denied") && !closed.contains("does not exist"), "{closed}");
    assert!(no_list.contains("'private/y.txt' does not exist") && !no_list.contains("is empty"), "{no_list}");
}

#[test]
fn an_absolute_path_inside_the_folder_is_used_and_one_outside_is_refused() {
    let dir = Folder::new().with("a.txt", "x");
    let read = |path: PathBuf| dir.call(&ReadFileTool, json!({"path": path.to_str().unwrap()}));
    let outside = read(dir.path().join("../other.txt"));
    assert!(outside.is_error && outside.content.contains("is not allowed"), "{}", outside.content);
    let detour = read(dir.path().join("sub/../../other.txt"));
    assert!(detour.is_error && detour.content.contains("is not allowed"), "{}", detour.content);

    let here = read(dir.path().join("a.txt"));
    assert!(!here.is_error && here.content.contains('x'), "{}", here.content);
    let around = read(dir.path().join("./sub/../a.txt"));
    assert!(!around.is_error && around.content.contains('x'), "{}", around.content);

    let written = dir.call(&WriteFileTool, json!({"path": dir.path().join("new/b.txt").to_str().unwrap(), "content": "y"}));
    assert!(!written.is_error, "{}", written.content);
    assert_eq!(std::fs::read_to_string(dir.path().join("new/b.txt")).unwrap(), "y");
}

#[test]
fn a_path_that_does_not_exist_leads_to_the_right_one() {
    let dir = Folder::new()
        .with("src/billing/document.py", "x")
        .with("src/billing/total.py", "x")
        .with("README.md", "x")
        .with("target/README.md", "x");
    let read = |path: &str| {
        let out = dir.call(&ReadFileTool, json!({"path": path}));
        assert!(out.is_error);
        out.content
    };
    let typo = read("src/billing/documnt.py");
    assert!(typo.contains("'src/billing/documnt.py' does not exist") && typo.contains("document.py"), "{typo}");
    let detour = read("nope/../src/billing/documnt.py");
    assert!(detour.contains("document.py") && !detour.contains("folder 'nope'"), "{detour}");
    let elsewhere = read("billing/total.py");
    assert!(elsewhere.contains("does not exist") && elsewhere.contains("src/billing/total.py"), "{elsewhere}");
    let folder = read("scr/new.py");
    assert!(folder.contains("the folder 'scr' does not exist") && folder.contains("src/"), "{folder}");
    let close_folder = read("srcs/billing/total.py");
    assert!(close_folder.ends_with("you probably mean 'src/billing/total.py'."), "{close_folder}");
    let under_file = read("README.md/part");
    assert!(under_file.contains("'README.md' is a file"), "{under_file}");
    let absolute = read(dir.path().join("src/billing/documnt.py").to_str().unwrap());
    assert!(absolute.contains("does not exist") && absolute.contains("document.py"), "{absolute}");
    let outside = read("../other.txt");
    assert!(outside.contains("leaves the workspace") && outside.contains("inside"), "{outside}");

    let edit = dir.call(&EditFileTool, json!({"path": "src/billing/totl.py", "old_text": "x", "new_text": "y"}));
    assert!(edit.content.contains("total.py") && edit.content.contains("use write_file"), "{}", edit.content);
    let edit = dir.call(&EditFileTool, json!({"path": "quite-new.txt", "old_text": "x", "new_text": "y"}));
    assert_eq!(edit.content, "'quite-new.txt' does not exist. To create a new file, use write_file.");
}

#[test]
fn a_folder_or_a_file_that_is_not_text_is_explained_by_every_file_tool() {
    let dir = Folder::new()
        .with("src/a.txt", "x")
        .with("logo.bin", b"\x7fELF\xff\x01\x01\0\0\0")
        .with("old.txt", b"caf\xe9\n")
        .with("empty.txt", "");
    let answer = |tool: &dyn Tool, args: Value| {
        let out = dir.call(tool, args);
        assert!(out.is_error, "{}", out.content);
        out.content
    };
    let folder = answer(&ReadFileTool, json!({"path": "src"}));
    assert!(folder.contains("list_dir"), "{folder}");
    let folder = answer(&WriteFileTool, json!({"path": "src", "content": "x"}));
    assert!(folder.contains("'src' is a folder") && folder.contains("src/"), "{folder}");
    let under = answer(&WriteFileTool, json!({"path": "src/a.txt/b.txt", "content": "x"}));
    assert!(under.contains("'src/a.txt' is a file"), "{under}");

    for tool in [&ReadFileTool as &dyn Tool, &EditFileTool] {
        let picture = answer(tool, json!({"path": "logo.bin", "old_text": "a", "new_text": "b"}));
        assert!(picture.contains("'logo.bin' is not a text file (10 bytes)"), "{picture}");
        let old = answer(tool, json!({"path": "old.txt", "old_text": "a", "new_text": "b"}));
        assert!(old.contains("not UTF-8"), "{old}");
    }
    let empty = answer(&EditFileTool, json!({"path": "empty.txt", "old_text": "", "new_text": "b"}));
    assert!(empty.contains("is empty") && empty.contains("use write_file"), "{empty}");
    assert_eq!(std::fs::read(dir.path().join("old.txt")).unwrap(), b"caf\xe9\n");
}

#[test]
fn a_file_that_is_no_text_is_read_in_the_form_a_model_takes() {
    let png = b"\x89PNG\r\n\x1a\n\0\0";
    let book = json!({"nbformat": 4, "metadata": {}, "cells": [
        {"cell_type": "markdown", "source": ["# Sales\n", "of May"]},
        {"cell_type": "code", "source": "print(6 * 7)", "outputs": [
            {"output_type": "stream", "name": "stdout", "text": ["42\n"]},
            {"output_type": "display_data", "data": {"image/png": "iVBORw0KGgoAAA=="}}
        ]}
    ]});
    let dir = Folder::new().with("logo.png", png).with("a.ipynb", book.to_string()).with("a.heic", b"\0\0\0\x18ftypheic\0\0");
    let picture = dir.call(&ReadFileTool, json!({"path": "logo.png"}));
    assert_eq!((picture.is_error, picture.content.as_str()), (false, "[eva: picture logo.png for inspection. Only say it was displayed if the interface confirms it.]\n"));
    assert_eq!(picture.summary, "read logo.png");
    assert_eq!((picture.pictures[0].mime, picture.pictures[0].bytes.as_slice()), ("image/png", &png[..]));

    let notebook = dir.call(&ReadFileTool, json!({"path": "a.ipynb"}));
    assert!(notebook.content.starts_with("[eva: read from a notebook. The file holds its cells as JSON"), "{}", notebook.content);
    assert!(notebook.content.contains("print(6 * 7)") && notebook.content.contains("\n42\n"), "{}", notebook.content);
    assert_eq!(notebook.pictures.len(), 1);
    let rest = dir.call(&ReadFileTool, json!({"path": "a.ipynb", "start_line": 3}));
    assert!(!rest.content.contains("# Sales") && rest.pictures.is_empty(), "a later part does not send them again");

    let other = dir.call(&ReadFileTool, json!({"path": "a.heic"}));
    assert!(other.is_error && other.content.contains("Make a PNG of it"), "{}", other.content);
}

// edit_help

fn edit(dir: &Folder, help: bool, path: &str, old_text: &str, new_text: &str) -> ToolOutput {
    let args = json!({"path": path, "old_text": old_text, "new_text": new_text});
    dir.call_with(&EditFileTool, args, |ctx| ctx.edit_help = help)
}

/// The lines after the first one of an answer: what the model can copy.
fn shown_lines(out: &ToolOutput) -> &str {
    out.content.split_once('\n').unwrap_or_else(|| panic!("no lines in: {}", out.content)).1
}

const CODE: &str = "fn main() {\n\tlet total = add(1, 2);\n\tprintln!(\"{total}\");\n}\n\nfn add(a: u32, b: u32) -> u32 {\n\ta + b\n}\n";

#[test]
fn without_the_switch_a_missed_edit_answers_as_before() {
    let dir = Folder::new().with("main.rs", CODE);
    let out = edit(&dir, false, "main.rs", "    let total = add(1, 2);", "    let total = 3;");
    assert_eq!(
        out.content,
        "refused to edit 'main.rs': old_text was not found. Call read_file on 'main.rs' to copy the exact lines before retrying."
    );
}

#[test]
fn a_missed_edit_shows_the_closest_lines_and_what_differs() {
    let dir = Folder::new().with("main.rs", CODE).with("windows.txt", CODE.replace('\n', "\r\n"));
    for path in ["main.rs", "windows.txt"] {
        let before = std::fs::read(dir.path().join(path)).unwrap();
        for (old, difference) in [
            ("    let total = add(1, 2);\n    println!(\"{total}\");", "only in spaces or tabs: the file has tabs"),
            ("\tlet Total = add(1, 2);\n\tprintln!(\"{total}\");", "only in upper and lower case"),
            ("\tlet total = add(1, 2);\n\tprintln!(“{total}”);", "only in the form of quotes or dashes"),
            ("  let Total = add(1, 2);\n  println!(\"{total}\");", "only in upper and lower case and spaces or tabs: the file has tabs"),
            ("\tlet total = add(1, 2);\n\tprintln!(\"{sum}\");", "first line that differs is line 3"),
        ] {
            let out = edit(&dir, true, path, old, "\tlet total = 3;");
            assert!(out.is_error);
            assert!(out.content.starts_with(&format!("refused to edit '{path}': old_text was not found.")), "{}", out.content);
            assert!(out.content.contains(difference), "{old}: {}", out.content);
            assert!(out.content.contains("closest lines") && out.content.contains("lines 2-3:\n"), "{}", out.content);
            assert_eq!(shown_lines(&out), "\tlet total = add(1, 2);\n\tprintln!(\"{total}\");");
            assert_eq!(std::fs::read(dir.path().join(path)).unwrap(), before, "an inexact match is never applied");
        }
        // What is shown can be copied back as it is.
        let out = edit(&dir, true, path, "    let total = add(1, 2);\n    println!(\"{total}\");", "x");
        let fixed = edit(&dir, true, path, shown_lines(&out), "\tprintln!(\"3\");");
        assert!(!fixed.is_error, "{}", fixed.content);
    }
    assert!(std::fs::read_to_string(dir.path().join("windows.txt")).unwrap().contains("{\r\n\tprintln!(\"3\");\r\n}"));
}

#[test]
fn text_that_only_misses_for_its_line_ends_says_so() {
    let dir = Folder::new().with("a.txt", "one\ntwo\nthree\n").with("mixed.txt", "one\r\ntwo\nthree\r\n");
    let out = edit(&dir, true, "a.txt", "\n\ntwo\nthree\n\n", "x");
    assert!(out.content.contains("only in line ends, or empty lines before or after it") && out.content.contains("lines 2-3:"), "{}", out.content);
    let out = edit(&dir, true, "a.txt", "two\r\nthree", "x");
    assert!(out.content.contains("only in its line ends: the file has no \\r") && out.content.contains("lines 2-3:"), "{}", out.content);
    let out = edit(&dir, true, "mixed.txt", "two\nthree\n", "x");
    assert!(out.content.contains("two kinds of line ends") && out.content.contains("one line"), "{}", out.content);
    assert!(!edit(&dir, true, "mixed.txt", "two", "x").is_error);
}

#[test]
fn a_line_that_goes_on_is_not_called_the_same() {
    let dir = Folder::new().with("main.rs", CODE).with("no-end.txt", "one\ntwo");
    let out = edit(&dir, true, "main.rs", "\tlet total = add(1, 2)\n", "x");
    assert!(out.content.contains("first line that differs is line 2"), "{}", out.content);
    let out = edit(&dir, true, "no-end.txt", "two\n", "x");
    assert!(out.content.contains("only in line ends, or empty lines") && out.content.contains("line 2:"), "{}", out.content);
    let windows = Folder::new().with("w.txt", "one\r\ntwo\r\nthree\r\n");
    let out = edit(&windows, true, "w.txt", "one\r\ntwo\nthree", "x");
    assert!(out.content.contains("only in line ends, or empty lines") && out.content.contains("lines 1-3:"), "{}", out.content);
}

#[test]
fn a_part_of_the_closest_text_is_not_offered_as_all_of_it() {
    let block: String = (1..=30).map(|n| format!("\tset({n}, \"value {n}\");\n")).collect();
    let dir = Folder::new().with("a.rs", format!("fn a() {{\n{block}}}\n"));
    let out = edit(&dir, true, "a.rs", &block.replace('\t', "    "), "\tset_all();\n");
    // Copying the 12 lines and sending the same new text would leave the other 18 behind.
    assert!(!out.content.contains("Copy old_text exactly from lines 2-13"), "{}", out.content);
    assert!(out.content.contains("\"start_line\":2,\"end_line\":31"), "{}", out.content);
    assert_eq!(shown_lines(&out).lines().count(), 12);
}

#[test]
fn a_very_long_old_text_in_a_large_file_is_compared_quickly() {
    let dir = Folder::new().with("large.txt", "let value = compute(input, 17);\n".repeat(30_000));
    let old = "some other long text (with, 18); ".repeat(2_000);
    let start = std::time::Instant::now();
    assert!(edit(&dir, true, "large.txt", &format!("{old}\n").repeat(12), "x").is_error);
    assert!(start.elapsed() < Duration::from_secs(20), "took {:?}", start.elapsed());
}

#[test]
fn a_part_of_a_line_finds_its_line() {
    let dir = Folder::new().with("main.rs", CODE);
    let out = edit(&dir, true, "main.rs", "add(1,2)", "add(3, 4)");
    assert!(out.content.contains("only in spaces or tabs") && out.content.contains("line 2:"), "{}", out.content);
}

#[test]
fn a_long_miss_shows_the_part_that_differs_within_its_limits() {
    let text: String = (1..=400).map(|n| format!("value number {n} is {}\n", n * 7)).collect();
    let dir = Folder::new().with("data.txt", &text).with("wide.txt", format!("{}\n", "wide ".repeat(400)).repeat(3));
    let old: String = text.lines().skip(99).take(60).collect::<Vec<_>>().join("\n").replace("number 140 is 980", "number 140 is 981");
    let out = edit(&dir, true, "data.txt", &old, "nothing");
    assert!(out.content.contains("first line that differs is line 140"), "{}", out.content);
    let shown = shown_lines(&out);
    assert!(shown.contains("number 140 is 980") && shown.lines().count() <= 12 && shown.len() <= 1000, "{shown}");

    let out = edit(&dir, true, "wide.txt", &"wide  ".repeat(300), "nothing");
    assert!(out.content.contains("very long") && out.content.len() < 500, "{}", out.content);
}

#[test]
fn text_that_is_there_twice_is_named_twice() {
    let dir = Folder::new().with("a.py", "def a():\n\treturn 1\n\ndef b():\n\treturn 1\n");
    let out = edit(&dir, true, "a.py", "    return 1", "    return 2");
    assert!(out.content.contains("also at line 5"), "{}", out.content);
}

#[test]
fn a_change_that_is_there_already_is_reported_without_a_write() {
    let dir = Folder::new().with("main.rs", CODE);
    let before = std::fs::metadata(dir.path().join("main.rs")).unwrap().modified().unwrap();
    let out = edit(&dir, true, "main.rs", "\tlet total = 0;", "\tlet total = add(1, 2);");
    assert!(!out.is_error);
    assert!(out.content.contains("appears to be in main.rs already, at line 2") && out.content.contains("Nothing was written"), "{}", out.content);
    assert_eq!(out.summary, "No change to main.rs", "the loop must not count it as a change");
    assert_eq!(tool_finish_phrase("edit_file", &json!({"path": "main.rs"}), &out), "No change to main.rs");
    assert_eq!(std::fs::metadata(dir.path().join("main.rs")).unwrap().modified().unwrap(), before);

    // A short text can be there by chance, and what old_text holds too proves nothing.
    for (old, new) in [
        ("let x = 1;", "a + b"),
        ("fn add(a: u32, b: u32) -> u32 {\n    a - b", "fn add(a: u32, b: u32) -> u32 {"),
    ] {
        let out = edit(&dir, true, "main.rs", old, new);
        assert!(out.is_error, "{}", out.content);
    }
    let twice = Folder::new().with("a.txt", "the same line\nthe same line\n");
    assert!(edit(&twice, true, "a.txt", "another line", "the same line").is_error);
}

#[test]
fn a_change_that_is_there_in_one_place_does_not_hide_a_miss_in_another() {
    let dir = Folder::new().with("a.py", "def a():\n\treturn helper(1, 2)\n\ndef b():\n\treturn 1 + 2 + 3\n");
    let out = edit(&dir, true, "a.py", "    return 1 + 2 + 3", "\treturn helper(1, 2)");
    assert!(out.is_error, "{}", out.content);
    assert!(out.content.contains("line 5:") && shown_lines(&out) == "\treturn 1 + 2 + 3", "{}", out.content);

    // Here the only near miss is the changed text itself.
    let out = edit(&dir, true, "a.py", "    return helper(1, 2)", "\treturn helper(1, 2)");
    assert!(!out.is_error && out.content.contains("at line 2"), "{}", out.content);
}

#[test]
fn a_copied_reading_note_is_not_compared() {
    let dir = Folder::new().with("main.rs", CODE);
    let old = "    let total = add(1, 2);\n    println!(\"{total}\");\n[eva: lines 2-3 of 8]";
    let out = edit(&dir, true, "main.rs", old, "\tlet total = 3;");
    assert!(out.content.contains("only in spaces or tabs") && out.content.contains("lines 2-3:"), "{}", out.content);
    let out = edit(&dir, true, "main.rs", "\tlet total = 0;\n[eva: lines 2-2 of 8]", "\tlet total = add(1, 2);\n[eva: lines 2-2 of 8]");
    assert!(!out.is_error && out.content.contains("at line 2"), "{}", out.content);
}

#[test]
fn a_miss_that_is_close_to_nothing_says_so_and_a_very_large_file_is_not_compared() {
    let dir = Folder::new().with("main.rs", CODE).with("large.txt", "some words here\n".repeat(70_000));
    let out = edit(&dir, true, "main.rs", "SELECT name FROM customers WHERE id = 7", "x");
    assert!(out.content.contains("nothing in this file is close to it") && out.content.contains("search_files"), "{}", out.content);
    for blank in ["\n\n\n\n", "   "] {
        assert!(edit(&dir, true, "main.rs", blank, "x").is_error);
    }
    let out = edit(&dir, true, "large.txt", "some  words here", "x");
    assert!(out.content.ends_with("Call read_file on 'large.txt' to copy the exact lines before retrying."), "{}", out.content);
}

/// Makes the given calls, last one first, and keeps what it was told about `run_command`.
struct Script {
    calls: Mutex<Vec<(&'static str, Value)>>,
    commands: Mutex<Vec<String>>,
}

impl Model for Script {
    fn complete(&self, _: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
        let command = tools.iter().find(|spec| spec.name == "run_command");
        self.commands.lock().unwrap().extend(command.map(|spec| spec.parameters_schema["properties"]["timeout_secs"].to_string()));
        let next = self.calls.lock().unwrap().pop();
        let finish_reason = if next.is_some() { FinishReason::ToolCalls } else { FinishReason::Stop };
        let content = if next.is_some() { String::new() } else { "Done.".to_string() };
        let call = |(name, args): (&str, Value)| ToolCall {
            id: "c1".into(),
            name: name.into(),
            arguments: args.to_string(),
            provider_data: None,
        };
        let tool_calls = next.into_iter().map(call).collect();
        Ok(ModelReply { content, reasoning: None, tool_calls, finish_reason, usage: None, provider_data: None })
    }
}

/// The first result of a turn that makes these calls through the whole loop, and what the model
/// was told about the time of a command.
fn turn(dir: &Folder, window: usize, tuning: HarnessTuning, calls: Vec<(&'static str, Value)>) -> (String, Vec<String>) {
    let config = HarnessConfig {
        context_budget: ContextBudget::new(window, 1_024, 0.80),
        command_timeout: Duration::from_secs(45),
        command_timeout_max: Duration::from_secs(90),
        tuning,
        ..HarnessConfig::default()
    };
    turn_with(dir, config, calls)
}

fn turn_with(dir: &Folder, config: HarnessConfig, mut calls: Vec<(&'static str, Value)>) -> (String, Vec<String>) {
    let harness = Harness::new(Workspace::new(dir.path()).unwrap(), config);
    let sessions = Folder::new();
    let mut session = Session::create(sessions.path(), "s").unwrap();
    calls.reverse();
    let model = Script { calls: Mutex::new(calls), commands: Mutex::default() };
    harness.run_turn(&model, &mut session, "Go", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    let result = session.messages().iter().find_map(|m| match m {
        Message::Tool { content, .. } => Some(content.to_string()),
        _ => None,
    });
    (result.unwrap(), model.commands.into_inner().unwrap())
}

#[test]
fn a_small_window_gets_the_closest_lines_whole() {
    let text: String = (1..=40).map(|n| format!("\tthe value of setting number {n} is not known yet\n")).collect();
    let dir = Folder::new().with("settings.txt", &text);
    let args = json!({"path": "settings.txt", "old_text": text.replace('\t', "    "), "new_text": "x"});
    let on = HarnessTuning::default().with("edit_help").unwrap();
    let (answer, _) = turn(&dir, 8_000, on, vec![("edit_file", args.clone())]);
    assert!(answer.ends_with("\tthe value of setting number 12 is not known yet"), "{answer}");
    let (plain, _) = turn(&dir, 8_000, HarnessTuning::default(), vec![("edit_file", args)]);
    assert!(plain.ends_with("to copy the exact lines before retrying."), "{plain}");
}

#[test]
fn the_model_is_told_the_times_the_owner_set_in_every_window() {
    let dir = Folder::new().with("a.txt", "one\n");
    let load = ("load_tools", json!({"names": ["run_command"]}));
    for window in [8_000, 32_000, 200_000] {
        let calls = if window == 8_000 { vec![load.clone()] } else { vec![("list_dir", json!({}))] };
        let (_, told) = turn(&dir, window, HarnessTuning::default(), calls);
        assert!(!told.is_empty(), "run_command was not offered at {window}");
        for text in told {
            assert!(text.contains("45 if left out, 90 at most"), "{window}: {text}");
        }
    }
}

// secrets

/// Hides what the hook of the daemon hides: a value it knows, and a private key from its first
/// to its last line.
struct Secrets;

const PASSWORD: &str = "pa\"ss\\word 4711";
const BEGIN: &str = concat!("-----BEGIN ", "PRIVATE KEY-----");
const END: &str = concat!("-----END ", "PRIVATE KEY-----");

impl ToolSecretHook for Secrets {
    fn restore_args(&self, _: &str, args: Value) -> Value {
        let password = serde_json::to_string(PASSWORD).unwrap();
        serde_json::from_str(&args.to_string().replace("LOCK", password.trim_matches('"'))).unwrap()
    }

    fn scrub_output(&self, text: &str) -> String {
        let mut safe = text.replace(PASSWORD, "LOCK");
        while let Some(from) = safe.find(BEGIN) {
            let to = safe[from..].find(END).map_or(safe.len(), |at| from + at + END.len());
            safe.replace_range(from..to, "[REDACTED]");
        }
        safe
    }
}

fn with_secrets(dir: &Folder, tool: &'static str, args: Value) -> String {
    let config = HarnessConfig { secret_hook: Some(Arc::new(Secrets)), output_limit: 6_000, ..HarnessConfig::default() };
    turn_with(dir, config, vec![(tool, args)]).0
}

fn key_lines(end: &str) -> String {
    (0..25).map(|n| format!("KEY{n:02}{}{end}", "Zq9".repeat(19))).collect()
}

#[cfg(unix)]
#[test]
fn a_key_is_not_shown_when_a_long_output_is_cut_inside_it() {
    let key = format!("{BEGIN}\n{}{END}\n", key_lines("\n"));
    let rows = |count: usize| (0..count).map(|n| format!("row {n:05} of log\n")).collect::<String>();
    for rows_after in (0..400).step_by(12) {
        let log = format!("{}{key}{}", rows(800), rows(rows_after));
        let dir = Folder::new().with("log.txt", log);
        let shown = with_secrets(&dir, "run_command", json!({"program": "cat", "args": ["log.txt"]}));
        assert!(!shown.contains("Zq9") && shown.contains("left out here (lines "), "{rows_after}: {shown}");
    }
}

/// Without the keys, less is left of what was kept than there is room for.
#[cfg(unix)]
#[test]
fn half_a_key_is_not_shown_when_a_long_output_is_nearly_all_keys() {
    let key = format!("{BEGIN}\n{}{END}\n", key_lines("\n"));
    for keys in 9..26 {
        for rows in [0, 1, 40] {
            let row = "a row of the log\n".repeat(rows);
            let dir = Folder::new().with("keys.txt", format!("{row}{}{row}", key.repeat(keys)));
            let shown = with_secrets(&dir, "run_command", json!({"program": "cat", "args": ["keys.txt"]}));
            assert!(!shown.contains("Zq9"), "{keys} keys, {rows} rows: {shown}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_hidden_argument_is_not_taken_for_a_wildcard() {
    let dir = Folder::new();
    let shown = with_secrets(&dir, "run_command", json!({"program": "ls", "args": [format!("{BEGIN}x{END}")]}));
    assert!(shown.contains("[REDACTED]") && !shown.contains("wildcards"), "{shown}");
}

#[test]
fn a_key_is_not_shown_when_a_long_line_is_cut_around_a_match() {
    let line = format!("{{\"name\":\"demo\",\"private_key\":\"{BEGIN}\\n{}{END}\\n\",\"id\":\"1\"}}", key_lines("\\n"));
    let dir = Folder::new().with("account.json", line);
    for query in ["END PRIVATE", "KEY12", "\"id\"", "\"name\""] {
        let shown = with_secrets(&dir, "search_files", json!({"query": query}));
        assert!(!shown.contains("Zq9") && shown.contains("account.json:1: "), "{query}: {shown}");
    }
    // The first match is in a hidden value, and half of that value ends what is looked at.
    let values = format!("{PASSWORD},").repeat(2_000);
    for more in 0..PASSWORD.len() {
        let dir = Folder::new().with("values.json", format!("{}{values}", "a,".repeat(more)));
        let shown = with_secrets(&dir, "search_files", json!({"query": "pa"}));
        assert!(shown.contains("values.json:1: ") && !shown.contains("pa\""), "{more}: {shown}");
    }
    // Of several keys in a row only little is left, so that what is looked at is shown from its
    // start. For some lengths that start is the end of a key.
    for more in 0..40 {
        let keys = format!("{BEGIN}{}{}{END},", key_lines(""), "Zq9".repeat(more)).repeat(12);
        let dir = Folder::new().with("keys.json", format!("{keys}needle,{keys}"));
        let shown = with_secrets(&dir, "search_files", json!({"query": "needle"}));
        assert!(!shown.contains("Zq9") && shown.contains("needle"), "{more}: {shown}");
    }
}

#[cfg(unix)]
#[test]
fn a_call_that_is_offered_instead_never_holds_a_restored_secret() {
    let dir = Folder::new().with("run.sh", "echo ok\n");
    for program in ["no-such-tool --login", "no-such-tool | sort", "./run.sh"] {
        let shown = with_secrets(&dir, "run_command", json!({"program": program, "args": ["LOCK"]}));
        assert!(shown.contains("LOCK") && !shown.contains("4711"), "{shown}");
    }
}

#[test]
fn a_file_the_person_sent_is_read_by_its_name_and_no_other_tool_gets_to_it() {
    let base = std::env::temp_dir().join(format!("eva-harness-sent-{}", std::process::id()));
    std::fs::create_dir_all(base.join("project/attached")).unwrap();
    std::fs::write(base.join("project/attached/own.txt"), "of the project").unwrap();
    std::fs::write(base.join("4711"), "one\ntwo\n").unwrap();
    let files = [("notes.txt".to_string(), base.join("4711"))].into();
    let workspace = eva_harness::Workspace::new(base.join("project")).unwrap().with_attached(files);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let ctx = ToolContext::new(&workspace, &stop);
    let read = |path: &str| ReadFileTool.run(json!({ "path": path, "start_line": 1 }), &ctx);
    assert!(read("attached/notes.txt").content.starts_with("one\ntwo\n"));
    assert!(read("./attached/notes.txt").content.starts_with("one\ntwo\n"));
    assert!(read("attached/own.txt").content.starts_with("of the project"));
    for path in ["notes.txt", "attached/4711", "attached/../4711", "attached/x/../notes.txt"] {
        assert!(read(path).is_error, "{path}");
    }
    assert!(EditFileTool.run(json!({ "path": "attached/notes.txt", "old_text": "one", "new_text": "1" }), &ctx).is_error);
    assert_eq!(std::fs::read_to_string(base.join("4711")).unwrap(), "one\ntwo\n");
    let _ = std::fs::remove_dir_all(base);
}

fn rows(from: usize, to: usize) -> String {
    (from..=to).map(|n| format!("row {n}\n")).collect()
}

#[test]
fn a_part_of_a_file_ends_where_the_file_or_the_room_ends() {
    let dir = Folder::new().with("a.txt", rows(1, 900));
    let read = |args: Value| dir.call_with(&ReadFileTool, args, |ctx| ctx.output_limit = 2_000).content;
    assert_eq!(read(json!({"path": "a.txt", "start_line": 899, "end_line": 950})), format!("{}[eva: lines 899-900 of 900]\n", rows(899, 900)));
    let full = read(json!({"path": "a.txt", "start_line": 100, "end_line": 600}));
    let last: usize = full.rsplit_once("[eva: lines 100-").unwrap().1.split_once(' ').unwrap().0.parse().unwrap();
    let next = last + 1;
    assert_eq!(full, format!("{}[eva: lines 100-{last} of 900; truncated, call read_file with start_line={next} and end_line=600 next]\n", rows(100, last)));
}

#[test]
fn a_damaged_word_file_is_named_as_damaged_by_read_file() {
    let dir = Folder::new()
        .with("broken.docx", b"PK\x03\x04this-is-not-a-valid-zip-or-docx-file-corrupted-bytes-9999")
        .with("truncated.docx", b"PK\x03\x04\x14\x00\x06\x00\x08\x00\x00\x00!\x00truncated");
    for name in ["broken.docx", "truncated.docx"] {
        let out = dir.call(&ReadFileTool, json!({ "path": name }));
        assert!(out.is_error, "{name} should fail: {}", out.content);
        assert!(out.content.contains("damaged") && !out.content.contains("is not a text file"), "{name}: {}", out.content);
    }
}

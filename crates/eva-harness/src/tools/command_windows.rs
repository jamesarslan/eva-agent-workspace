//! What a command needs on Windows alone: a line for `cmd` with its quotes as they are, and
//! programs such as `npm` that are a `.cmd` file.

use std::ffi::OsStr;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn new_command(program: &str, args: &[String]) -> Command {
    let mut cmd = Command::new(script_on_path(program, std::env::var_os("PATH").as_deref()).unwrap_or_else(|| program.into()));
    match line_for_cmd(program, args) {
        Some((before, line)) => cmd.args(before).args(["/S", "/C"]).raw_arg(line),
        None => cmd.args(args),
    };
    cmd
}

/// The words before `/C`, and the line after it as `cmd /S` has to get it. Other programs read
/// `\"` as a quote, `cmd` does not: it would look for the text `test result\`.
///
/// `/S` takes away the first and the last quote and nothing else. So `cmd` runs exactly the line
/// that Eva's rules have read (`line_of_cmd` in eva-approvals).
fn line_for_cmd<'a>(program: &str, args: &'a [String]) -> Option<(&'a [String], String)> {
    let name = program.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    if name != "cmd" && name != "cmd.exe" {
        return None;
    }
    let at = args.iter().position(|arg| !arg.starts_with('/') || arg.eq_ignore_ascii_case("/c"))?;
    if !args[at].eq_ignore_ascii_case("/c") || args[..at].iter().any(|arg| arg.contains([' ', '"'])) {
        return None;
    }
    let word = |arg: &String| if arg.is_empty() || arg.contains([' ', '\t']) { format!("\"{arg}\"") } else { arg.clone() };
    let line = match &args[at + 1..] {
        [] => return None,
        [line] => line.clone(),
        words => words.iter().map(word).collect::<Vec<_>>().join(" "),
    };
    let line = line.trim();
    let has_its_own = line.len() > 1 && line.starts_with('"') && line.ends_with('"');
    Some((&args[..at], if has_its_own { line.to_string() } else { format!("\"{line}\"") }))
}

/// The `.cmd` or `.bat` file that a bare name means, as in a terminal. `None` when a real program
/// comes first, because Windows finds that one itself.
fn script_on_path(program: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    if program.is_empty() || program.contains(['/', '\\', ':', '.']) {
        return None;
    }
    std::env::split_paths(path?).filter(|dir| dir.is_absolute()).find_map(|dir| {
        let found = ["com", "exe", "bat", "cmd"].iter().map(|end| dir.join(format!("{program}.{end}"))).find(|file| file.is_file())?;
        Some(Some(found).filter(|file| is_script(file)))
    })?
}

fn is_script(file: &Path) -> bool {
    file.extension().is_some_and(|end| end == "bat" || end == "cmd")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printed(program: &str, args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        let out = new_command(program, &args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().replace("\r\n", "|")
    }

    #[test]
    fn a_line_for_cmd_keeps_its_quotes() {
        for (line, wanted) in [
            (r#"echo "a  b""#, r#""a  b""#),
            (r#"echo test result| findstr "test result""#, "test result"),
            (r#"set "X=1 2"&& echo ok"#, "ok"),
            (r#"echo "a & b" & echo c"#, r#""a & b" |c"#),
            // Quotes around the whole line belong to cmd.
            (r#""echo a b""#, "a b"),
        ] {
            assert_eq!(printed("cmd", &["/C", line]), wanted, "{line}");
            assert_eq!(printed("cmd.exe", &["/d", "/c", line]), wanted, "{line}");
        }
        assert_eq!(printed("cmd", &["/C", "echo", "a  b", "c"]), r#""a  b" c"#);
    }

    #[test]
    fn what_stands_in_quotes_is_never_a_command_of_its_own() {
        // Without /S, cmd takes away the first and the last quote here and runs `echo two`.
        let line = r#""%ComSpec%" /d /c echo "one & echo two" three"#;
        assert_eq!(printed("cmd", &["/C", line]), r#""one & echo two" three"#);
    }

    /// The same forms as in `quotes_around_a_line_and_several_words_are_read_as_cmd_gets_them` of
    /// eva-approvals, which reads the line before it runs.
    #[test]
    fn quotes_and_several_words_make_the_line_that_the_rules_read() {
        for (args, wanted) in [
            // A second command.
            (&[r#""echo x& echo two""#][..], "x|two"),
            (&["echo", r#"a"& echo two & echo "b"#], r#""a"|two |"b""#),
            (&["echo", "a", "&", "echo", "two"], "a |two"),
            (&["\"echo", "two\""], "two"),
            (&["\"", "echo two", "\""], ""),
            (&[" \"echo two\" "], "two"),
            // Text of one `echo`.
            (&["echo", "a & echo two"], r#""a & echo two""#),
            (&["echo", "a&echo two"], r#""a&echo two""#),
            (&[r#""echo a" & echo two & echo "b""#], r#"a" & echo two & echo "b"#),
        ] {
            assert_eq!(printed("cmd", &[&["/C"], args].concat()), wanted, "{args:?}");
            assert_eq!(printed("cmd", &[&["/d", "/s", "/c"], args].concat()), wanted, "{args:?}");
        }
    }

    #[test]
    fn other_programs_and_other_forms_of_cmd_get_their_words_unchanged() {
        let words = |args: &[&str]| args.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert!(line_for_cmd("python", &words(&["/C", "x"])).is_none());
        assert!(line_for_cmd("cmd", &words(&["/C"])).is_none());
        assert!(line_for_cmd("cmd", &words(&["/Cdir"])).is_none());
        assert!(line_for_cmd("cmd", &words(&["dir", "/C", "x"])).is_none());
        assert!(line_for_cmd(r"C:\Windows\System32\CMD.EXE", &words(&["/C", "dir"])).is_some());
    }

    #[test]
    fn a_bare_name_finds_the_script_a_terminal_would_start() {
        let folder = std::env::temp_dir().join(format!("eva-script-on-path-{}", std::process::id()));
        let (first, second) = (folder.join("first"), folder.join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        std::fs::write(first.join("demo-tool.cmd"), "@echo off\r\necho got %1\r\n").unwrap();
        std::fs::write(second.join("demo-real.exe"), "").unwrap();
        std::fs::write(second.join("demo-real.cmd"), "").unwrap();
        std::fs::write(second.join("demo-page.ps1"), "").unwrap();
        let path = std::env::join_paths([&first, &second]).unwrap();
        let found = |program| script_on_path(program, Some(&path));
        assert_eq!(found("demo-tool"), Some(first.join("demo-tool.cmd")));
        for other in ["demo-real", "demo-page", "demo-none", "demo-tool.cmd", r".\demo-tool", ""] {
            assert_eq!(found(other), None, "{other}");
        }
        assert_eq!(printed(found("demo-tool").unwrap().to_str().unwrap(), &["one"]), "got one");
        std::fs::remove_dir_all(folder).unwrap();
    }
}

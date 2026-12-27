//! Lines that start with "!": they run in the shell of the person, and Eva sees them with the next
//! message.

use super::person;
use crate::chat::short_folder;
use eva_tui::{clean, lasted, Action, Keys, Paint, Screen};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Rows of the output that are shown.
const ROWS: usize = 200;
/// What Eva gets of it, the start and the end.
const FOR_EVA: usize = 8_000;
/// Kept while it runs, so that an endless output needs no endless memory.
const KEPT: usize = 4 * 1024 * 1024;

/// Run one line in `folder`. The answer is the piece of text for the next message.
pub(crate) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, line: &str, folder: Option<&Path>) -> io::Result<Option<String>> {
    let (line, tells) = match line.trim_start_matches('!').trim() {
        line if line.is_empty() => {
            screen.say("Write a command behind !. !! runs one that Eva does not see.", Paint::dim)?;
            return Ok(None);
        }
        trimmed => (trimmed.to_string(), !line.trim_start().starts_with("!!")),
    };
    let Some(folder) = folder else {
        screen.say("This session works on another computer, so ! is not here.", Paint::dim)?;
        return Ok(None);
    };
    if !person::only(screen, person::changes_eva)? {
        return Ok(None);
    }
    let began = Instant::now();
    let mut child = match start(&line, folder, Stdio::null()) {
        Ok(child) => child,
        Err(e) => {
            screen.say(&format!("That could not be started: {e}"), Paint::bad)?;
            return Ok(None);
        }
    };
    let (tell, output) = channel::<String>();
    let pipes: [Option<Box<dyn Read + Send>>; 2] =
        [child.stdout.take().map(|pipe| Box::new(pipe) as _), child.stderr.take().map(|pipe| Box::new(pipe) as _)];
    for pipe in pipes.into_iter().flatten() {
        let tell = tell.clone();
        std::thread::spawn(move || {
            let mut pipe = BufReader::new(pipe);
            let mut row = Vec::new();
            // A line without an end is cut into pieces.
            while matches!(pipe.by_ref().take(64 * 1024).read_until(b'\n', &mut row), Ok(1..)) {
                if tell.send(String::from_utf8_lossy(&row).trim_end_matches(['\n', '\r']).to_string()).is_err() {
                    break;
                }
                row.clear();
            }
        });
    }
    drop(tell);
    screen.set_status("Running. Esc stops it")?;
    let (mut kept, mut rows, mut stopped, mut open) = (String::new(), 0, false, true);
    let (mut over, mut last) = (None, Instant::now());
    let status = loop {
        if open {
            let mut next = output.recv_timeout(Duration::from_millis(20));
            for _ in 0..500 {
                match next {
                    Ok(row) => {
                        rows += 1;
                        last = Instant::now();
                        if rows <= ROWS {
                            screen.say(&clean(&row), |_, row| row.to_string())?;
                        }
                        if kept.len() < KEPT {
                            kept.push_str(&row);
                            kept.push('\n');
                        }
                        next = output.try_recv().map_err(|_| RecvTimeoutError::Timeout);
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        open = false;
                        break;
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
        match screen.poll(Duration::ZERO, true)? {
            Some(Action::Escape | Action::Interrupt | Action::Leave) if !stopped => {
                stopped = true;
                stop(&mut child);
            }
            // It waits until the command is done.
            Some(Action::Submit(message)) => screen.editor().give_back([message]),
            _ => {}
        }
        over = over.or(child.try_wait()?);
        // Something it left behind can keep the output open for ever.
        if let Some(status) = over.filter(|_| !open || stopped || last.elapsed() > Duration::from_millis(300)) {
            break status;
        }
    };
    screen.set_status("")?;
    if rows > ROWS {
        screen.say(&format!("… {} more rows", rows - ROWS), Paint::dim)?;
    }
    let took = lasted(began.elapsed());
    let place = short_folder(folder);
    let end = match status.code() {
        _ if stopped => "stopped by the person".to_string(),
        Some(code) => format!("exit status {code}"),
        None => "ended by a signal".to_string(),
    };
    let sees = if tells { " · Eva sees this with your next message" } else { "" };
    if status.success() && !stopped {
        screen.say(&format!("{} Ran here in {place} · {took}{sees}", screen.paint().signs().write(eva_tui::DONE)), Paint::dim)?;
    } else {
        screen.say(&format!("{} {end} in {place} · {took}{sees}", screen.paint().signs().write(eva_tui::FAILED)), Paint::warn)?;
    }
    if !tells {
        return Ok(None);
    }
    let kept = eva_agent::secrets::without_keys(&clean(&kept));
    let shown = eva_harness::start_and_end(kept.trim_end(), FOR_EVA);
    Ok(Some(eva_tui::ran_piece(&eva_agent::secrets::without_keys(&line), &format!("in {place}, {end}"), &shown)))
}

/// The shell of the person, without the keyboard, and with everything it starts in one group.
pub(crate) fn start(line: &str, folder: &Path, input: Stdio) -> io::Result<Child> {
    #[cfg(windows)]
    let mut command = {
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-NonInteractive", "-Command", line]);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        use std::os::unix::process::CommandExt;
        let shell = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty()).unwrap_or_else(|| "/bin/sh".into());
        let mut command = Command::new(shell);
        command.args(["-c", line]).process_group(0);
        command
    };
    // A program of the person needs none of Eva's own keys.
    eva_harness::without_own_keys(&mut command);
    command.current_dir(folder).stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
}

/// Stop it and everything it started.
pub(crate) fn stop(child: &mut Child) {
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    #[cfg(not(windows))]
    let _ = Command::new("kill").args(["-s", "KILL", "--", &format!("-{}", child.id())]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    let _ = child.kill();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use eva_tui::testing::{press, show, Reader};
    use eva_tui::KeyCode;

    #[test]
    fn a_line_runs_in_the_folder_and_eva_gets_its_words() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.txt"), "").unwrap();
        let (mut screen, paper) = Reader::sit((400, 24), vec![]);
        let piece = run(&mut screen, "!ls; echo wrong >&2; exit 3", Some(folder.path())).unwrap().unwrap();
        assert!(piece.contains("a.txt\n") && piece.contains("wrong") && piece.contains("exit status 3"), "{piece}");
        // The name of a temporary folder can be so long that the last row goes on in a second one.
        let said = show(paper.text().as_bytes(), 400).join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(said.contains("a.txt") && said.contains("Eva sees this with your next message"), "{said}");
        assert!(run(&mut screen, "!!ls", Some(folder.path())).unwrap().is_none());
        assert!(run(&mut screen, "!cat", Some(folder.path())).unwrap().unwrap().contains("exit status 0"), "it gets no keys");
        assert!(run(&mut screen, "!ls", None).unwrap().is_none() && paper.text().contains("another computer"));
    }

    #[test]
    fn escape_stops_it_with_everything_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("child");
        let (mut screen, paper) = Reader::sit((80, 24), vec![("ready", vec![press(KeyCode::Esc)])]);
        let began = Instant::now();
        run(&mut screen, "!sh -c 'echo $$ > child; echo ready; sleep 60' & wait", Some(folder.path())).unwrap();
        assert!(began.elapsed() < Duration::from_secs(20) && paper.text().contains("stopped by the person"));
        let id = std::fs::read_to_string(file).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let there = Command::new("kill").args(["-0", id.trim()]).stderr(Stdio::null()).status().unwrap();
        assert!(!there.success(), "its child is gone too");
    }
}

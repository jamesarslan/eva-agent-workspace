//! Linux desktops, through `notify-send`.
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::{line, Message, Notice, MAX_BODY, MAX_TITLE};

/// How long Eva waits for a press. Then the helper program ends, and the message stays in the
/// desktop's list. (A desktop entry in the message would make GNOME remove it at that moment.)
const WAIT: Duration = Duration::from_secs(60);

pub(crate) fn notice(title: String, text: String, _link: &str) -> Notice {
    Notice {
        program: "notify-send".into(),
        args: vec!["--app-name=Eva".into(), "--icon=eva".into(), "--".into(), title, text],
        env: vec![],
    }
}

/// Show it, and open its page when the person presses it.
pub(crate) fn show(message: &Message) -> Result<(), String> {
    show_with(Path::new("notify-send"), message, WAIT, &open)
}

fn show_with(program: &Path, message: &Message, wait: Duration, open: &dyn Fn(&str)) -> Result<(), String> {
    let mut notice = notice(line(message.title, MAX_TITLE), markup(&line(message.text, MAX_BODY)), message.link);
    let waits = !message.link.is_empty() && knows_actions(program);
    if waits {
        // GNOME, KDE and the others send `default` for a press on the message itself.
        notice.args.insert(0, "--action=default=Open".into());
    }
    let mut child = Command::new(program)
        .args(&notice.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("notify-send could not start: {e}"))?;
    match end(&mut child, wait)? {
        // Still open after the minute: it was shown, and nobody pressed it.
        None => Ok(()),
        Some(false) => Err("notify-send did not show the notification.".into()),
        Some(true) => {
            let mut answer = String::new();
            let _ = child.stdout.take().map(|mut out| out.read_to_string(&mut answer));
            if waits && answer.trim() == "default" {
                open(message.link);
            }
            Ok(())
        }
    }
}

/// Whether the program ended well, or `None` when it had to be ended after `wait`.
fn end(child: &mut Child, wait: Duration) -> Result<Option<bool>, String> {
    let since = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status.success())),
            Ok(None) if since.elapsed() < wait => std::thread::sleep(Duration::from_millis(100)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("notify-send stopped answering: {e}"));
            }
        }
    }
}

/// `--action` came with version 0.8 of `notify-send`.
fn knows_actions(program: &Path) -> bool {
    Command::new(program)
        .arg("--help")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("--action"))
}

/// Desktops read the text as markup. Without this, a text could bring its own link or picture.
fn markup(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Open the page in Eva's window, or in the browser when the `eva` program is not beside this one.
fn open(link: &str) {
    let eva = std::env::current_exe().ok().and_then(|me| Some(me.parent()?.join("eva"))).filter(|p| p.is_file());
    let command = opener(eva, link);
    // Eva may have started before the person signed in, and then she does not know their screen.
    // The service manager does, so it starts the window, and the window stays when `eva` ends.
    let mut managed: Vec<String> =
        ["--user", "--collect", "--quiet", "--property=KillMode=process"].map(String::from).into();
    managed.extend(std::env::var("EVA_HOME").map(|home| format!("--setenv=EVA_HOME={home}")));
    managed.push("--".into());
    managed.extend(command.clone());
    if !run("systemd-run", &managed) {
        run(&command[0], &command[1..]);
    }
}

fn opener(eva: Option<PathBuf>, link: &str) -> Vec<String> {
    match (eva, link.split_once("/#/")) {
        (Some(eva), Some((_, page))) => {
            vec![eva.display().to_string(), "open".into(), "--app".into(), "--page".into(), format!("#/{page}")]
        }
        _ => vec!["xdg-open".into(), link.into()],
    }
}

fn run(program: &str, args: &[String]) -> bool {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_page_opens_in_evas_window_or_else_in_the_browser() {
        let link = "http://127.0.0.1:4310/#/routines?routine=r-1";
        assert_eq!(
            opener(Some("/usr/bin/eva".into()), link),
            ["/usr/bin/eva", "open", "--app", "--page", "#/routines?routine=r-1"]
        );
        assert_eq!(opener(None, link), ["xdg-open", link]);
    }

    #[test]
    fn a_text_brings_no_markup_of_its_own() {
        assert_eq!(markup("<a href=\"x\">Pay</a> & go"), "&lt;a href=\"x\"&gt;Pay&lt;/a&gt; &amp; go");
    }

    /// A stand-in for `notify-send` that writes down its words and then does `does`.
    #[cfg(unix)]
    fn stand_in(name: &str, help: &str, does: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("eva-notify-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("notify-send");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = --help ]; then echo '{help}'; exit; fi\nprintf '%s\\n' \"$@\" > {}\n{does}\n",
            dir.join("words").display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test that starts a program at this moment can hold the new file open for a
        // blink, and Linux does not start a file that somebody writes.
        while Command::new(&program).arg("--help").output().is_err_and(|e| e.kind() == std::io::ErrorKind::ExecutableFileBusy) {
            std::thread::sleep(Duration::from_millis(5));
        }
        program
    }

    #[cfg(unix)]
    #[test]
    fn a_press_opens_the_page_and_waiting_ends() {
        let message = Message { title: "Eva", text: "Done & <b>dusted</b>", link: "http://127.0.0.1:4310/#/routines" };
        let opened = RefCell::new(Vec::new());
        let show = |program: &Path, wait| show_with(program, &message, wait, &|link| opened.borrow_mut().push(link.to_owned()));

        let pressed = stand_in("pressed", "  -A, --action=[NAME=]Text", "echo default");
        show(&pressed, WAIT).unwrap();
        assert_eq!(opened.take(), [message.link]);
        let words = std::fs::read_to_string(pressed.with_file_name("words")).unwrap();
        assert_eq!(words, "--action=default=Open\n--app-name=Eva\n--icon=eva\n--\nEva\nDone &amp; &lt;b&gt;dusted&lt;/b&gt;\n");

        // An older version is asked for no button and answers at once.
        let old = stand_in("old", "  -u, --urgency=LEVEL", "echo default");
        show(&old, WAIT).unwrap();
        assert!(!std::fs::read_to_string(old.with_file_name("words")).unwrap().contains("--action"));
        assert!(opened.take().is_empty());

        // Nobody presses: the program ends with the wait and leaves nothing behind.
        let ignored = stand_in("ignored", "--action", "echo $$ > \"$0.pid\"; exec sleep 30");
        let since = Instant::now();
        show(&ignored, Duration::from_millis(400)).unwrap();
        assert!(since.elapsed() < Duration::from_secs(20) && opened.take().is_empty());
        if let Ok(pid) = std::fs::read_to_string(ignored.with_file_name("notify-send.pid")) {
            assert!(!run("kill", &["-0".into(), pid.trim().into()]), "the program is still there");
        }

        let refused = stand_in("refused", "--action", "exit 1");
        assert!(show(&refused, WAIT).is_err());
        for program in [pressed, old, ignored, refused] {
            let _ = std::fs::remove_dir_all(program.parent().unwrap());
        }
    }
}

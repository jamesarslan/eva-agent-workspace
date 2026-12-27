use super::*;
use crate::identity::{posix_revoke_key_command, win_pairing_script, win_revoke_script, WIN_KEY_FILE};
use crate::tests::FakeHost;
use std::sync::{Arc, Mutex};

const PASSWORD: &str = "correct horse battery";
const PRINT: &str = "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU";
const HELPER: &str = "/opt/eva/eva-d";
const NEW: &str = "No ED25519 host key is known for gpu-box and you have requested strict checking.\nHost key verification failed.";
const CHANGED: &str = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nOffending ED25519 key in /home/user/.ssh/known_hosts:3\nHost key for gpu-box has changed and you have requested strict checking.\nHost key verification failed.";

/// The computer at the other end, as ssh shows it.
#[derive(Clone)]
struct Other {
    print: &'static str,
    known: bool,
    changed: bool,
    methods: &'static str,
    banner: &'static str,
    /// Whether Eva's key is in its list.
    key: bool,
    /// Whether a key of this person works there.
    open: bool,
    ssh: &'static str,
}

impl Default for Other {
    fn default() -> Self {
        Self {
            print: PRINT, known: false, changed: false, methods: "publickey,password",
            banner: "OpenSSH_9.6", key: false, open: false, ssh: "OpenSSH_10.0p2, OpenSSL 3.5",
        }
    }
}

type Shared = Arc<Mutex<Other>>;

fn out(code: i32, stdout: &str, stderr: &str) -> Result<CommandOutput, CommandError> {
    Ok(CommandOutput { exit_code: code, stdout: stdout.into(), stderr: stderr.into() })
}

fn setup(other: Other) -> (Machines<FakeHost>, Shared) {
    let shared = Arc::new(Mutex::new(other));
    let m = Machines::new("/fake-data", FakeHost::new());
    let there = shared.clone();
    let answer = move |argv: &[String]| {
        let other = there.lock().unwrap().clone();
        let has = |word: &str| argv.iter().any(|a| a.contains(word));
        let last = argv.last().unwrap().as_str();
        if argv[0] == "ssh-keygen" {
            return match argv[1].as_str() {
                "-lf" => out(0, &format!("256 {} gpu-box (ED25519)\n", other.print), ""),
                _ => out(0, "", ""),
            };
        }
        if has("-V") {
            return out(0, "", other.ssh);
        }
        if has("-G") {
            return out(0, "user mila\nhostname gpu-box\nport 22\n", "");
        }
        let banner = format!("debug1: Remote protocol version 2.0, remote software version {}\n", other.banner);
        if has("accept-new") {
            return out(255, "", &format!("{banner}mila@gpu-box: Permission denied ({}).", other.methods));
        }
        if other.changed {
            return out(255, "", CHANGED);
        }
        if !other.known && !has("known_hosts") {
            return out(255, "", NEW);
        }
        let own = has("workbench_ed25519") && other.key;
        if !(own || other.open && !has("IdentitiesOnly")) {
            return out(255, "", &format!("{banner}mila@gpu-box: Permission denied ({}).", other.methods));
        }
        let key = if own { "/fake-data/ssh/x/workbench_ed25519" } else { "/home/user/.ssh/id_ed25519" };
        let said = format!("{banner}debug1: Server accepts key: {key} ED25519 SHA256:x\n");
        let windows = other.banner.contains("Windows");
        match last {
            WIN_DETECT if windows => out(0, "Windows_NT\r\n", &said),
            WIN_DETECT => out(0, "%OS% :OS\n", &said),
            _ if windows => out(0, r#"{"system":"Windows 11","hostname":"GPU-ROOM"}"#, &said),
            _ => out(0, r#"{"system":"Linux","system_name":"Fedora Linux 43","hostname":"gpu-room.example.com"}"#, &said),
        }
    };
    m.host().on_run(answer, |argv, files| {
        // ssh writes the key it was shown, and ssh-keygen writes a pair.
        if argv.iter().any(|a| a == "StrictHostKeyChecking=accept-new") {
            let file = argv.iter().find_map(|a| a.strip_prefix("UserKnownHostsFile=")).unwrap();
            files.insert(file.trim_matches('"').into(), b"gpu-box ssh-ed25519 AAAAhost\n".to_vec());
        }
        if argv[0] == "ssh-keygen" && argv[1] == "-q" {
            let key = PathBuf::from(argv.last().unwrap());
            files.insert(key.with_extension("pub"), b"ssh-ed25519 AAAAeva eva-1234\n".to_vec());
            files.insert(key, b"PRIVATE".to_vec());
        }
    });
    (m, shared)
}

fn ask<'a>(password: bool) -> Request<'a> {
    Request {
        address: "gpu-box",
        user: "mila",
        password: password.then(|| Secret::new(PASSWORD.into())),
        helper: Some(Path::new(HELPER)),
        ..Request::default()
    }
}

fn yes<'a>(password: bool) -> Request<'a> {
    Request { confirmed: Some(PRINT), ..ask(password) }
}

const QUESTION: &str = "mila@gpu-box's password: ";

/// Everything that Eva wrote down or handed to another program.
fn traces(m: &Machines<FakeHost>) -> String {
    let mut all: String = m.host().files().iter()
        .map(|(p, b)| format!("{} {}\n", p.display(), String::from_utf8_lossy(b))).collect();
    for c in m.host().commands() {
        all += &c.argv.join(" ");
        all += &String::from_utf8_lossy(c.stdin.as_deref().unwrap_or_default());
    }
    all
}

/// A password run: the questions of ssh, its end, and whether Eva's key got into the list there.
fn run(m: &Machines<FakeHost>, other: &Shared, prompts: &[&str], code: i32, stderr: &str, adds: bool) {
    let there = other.clone();
    m.host().push_asks(crate::tests::Asks {
        prompts: prompts.iter().map(|p| (*p).to_owned()).collect(),
        end: out(code, "", stderr),
        then: Box::new(move || there.lock().unwrap().key |= adds),
    });
}

fn password_runs(m: &Machines<FakeHost>) -> Vec<Vec<String>> {
    m.host().commands().into_iter().map(|c| c.argv)
        .filter(|a| a.iter().any(|w| w == "PubkeyAuthentication=no")).collect()
}

#[test]
fn a_new_computer_is_added_with_a_yes_and_one_password() {
    let (m, other) = setup(Other::default());
    // First its key, before anybody is asked for a password.
    let first = m.connect(ask(true)).unwrap();
    assert_eq!(first.state, State::NewKey);
    assert_eq!(first.fingerprint.as_deref(), Some(PRINT));
    assert_eq!(first.command.as_deref(), Some("ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub"));
    // Then the password, because no key works.
    let second = m.connect(yes(false)).unwrap();
    assert_eq!((second.state, second.user.as_deref()), (State::SignIn, Some("mila")));
    assert!(password_runs(&m).is_empty() && m.host().given().is_empty());
    assert!(m.host().files().is_empty(), "nothing is kept before a key has worked");

    run(&m, &other, &[QUESTION], 0, "", true);
    let before = m.host().commands().len();
    let done = m.connect(yes(true)).unwrap();
    assert_eq!((done.state, done.target.as_str()), (State::Connected, "mila@gpu-box"));
    // The keys were refused in the step before. Another refusal could make the server shut the door.
    let has = |argv: &[String], word: &str| argv.iter().any(|a| a == word);
    let tried = m.host().commands()[before..].iter().take_while(|c| !has(&c.argv, "PubkeyAuthentication=no"))
        .filter(|c| has(&c.argv, WIN_DETECT)).count();
    assert_eq!(tried, 1, "only the look at its key");
    assert_eq!(m.host().given(), [(PASSWORD.into(), PathBuf::from(HELPER))]);
    // The name comes from the address, the rest from the computer.
    assert_eq!(m.labels()["mila@gpu-box"], "gpu-box");
    let record = m.system("mila@gpu-box").unwrap();
    assert!(record.own_key && record.last_check.unwrap().reachable);
    assert_eq!(record.system.as_deref(), Some("Fedora Linux 43"));

    // One try, by password only, against the one key the person said yes to.
    let [args] = &password_runs(&m)[..] else { panic!("one password run") };
    let all = args.join(" ");
    for part in [
        "BatchMode=no", "StrictHostKeyChecking=yes", "NumberOfPasswordPrompts=1", "ControlPath=none",
        "PreferredAuthentications=password,keyboard-interactive", "ForwardAgent=no",
        "known_hosts.new\"", if cfg!(windows) { "GlobalKnownHostsFile=NUL" } else { "GlobalKnownHostsFile=/dev/null" },
    ] {
        assert!(all.contains(part), "{part}: {all}");
    }
    let add_cmd = args.last().unwrap();
    assert!(
        add_cmd.starts_with("sh -c '(umask 077; dir=\"$HOME/.ssh\"; [ -L \"$dir\" ] && exit 1;")
            && add_cmd.contains("authorized_keys")
            && !add_cmd.contains('!'),
        "{add_cmd}"
    );
    // Every later call trusts that key and offers only Eva's own.
    let later = m.batch_ssh_argv("mila@gpu-box").unwrap().join(" ");
    assert!(later.contains("/known_hosts\"") && later.ends_with("-o IdentitiesOnly=yes"), "{later}");
    let kept: Vec<_> = m.host().files().into_keys().filter(|p| p.ends_with("known_hosts")).collect();
    assert_eq!(kept.len(), 1);
    assert!(!m.host().files().keys().any(|p| p.ends_with("known_hosts.new")));
    assert!(!traces(&m).contains(PASSWORD));

    // Taking it away takes all of that away, and the next time starts at the beginning.
    m.remove("mila@gpu-box").unwrap();
    other.lock().unwrap().key = false;
    assert_eq!(m.connect(ask(false)).unwrap().state, State::NewKey);
}

#[test]
fn keys_that_already_work_need_no_password() {
    let (m, _) = setup(Other { known: true, open: true, ..Other::default() });
    let mut mine = ask(false);
    (mine.address, mine.name) = ("192.0.2.10", "");
    assert_eq!(m.connect(mine).unwrap().state, State::Connected);
    // An address says nothing, so the computer names itself.
    assert_eq!(m.labels()["mila@192.0.2.10"], "gpu-room");
    let record = m.system("mila@192.0.2.10").unwrap();
    assert!(!record.own_key);
    assert!(!m.host().files().keys().any(|p| p.to_string_lossy().contains("workbench_ed25519")));
    assert!(m.connect(Request { address: "mila@192.0.2.10", ..Request::default() })
        .unwrap_err().message().contains("already here, as gpu-room"));
}

#[test]
fn an_address_with_a_port_keeps_it_for_every_later_call() {
    let (m, other) = setup(Other::default());
    let with_port = |password| Request { address: "ssh://mila@gpu-box:2222", user: "", ..yes(password) };
    run(&m, &other, &[QUESTION], 0, "", true);
    assert_eq!(m.connect(with_port(true)).unwrap().state, State::Connected);
    for c in m.host().commands().iter().filter(|c| c.argv[0] == "ssh" && c.argv.len() > 2) {
        assert_eq!(c.argv.windows(2).filter(|w| w[0] == "-p" && w[1] == "2222").count(), 1, "{:?}", c.argv);
    }
    assert_eq!(m.port("mila@gpu-box"), Some(2222));
}

#[test]
fn a_wrong_password_is_tried_once_and_leaves_nothing() {
    let (m, other) = setup(Other { known: true, methods: "publickey,password,keyboard-interactive", ..Other::default() });
    // ssh would ask a second time in the other way. Eva does not answer that.
    run(&m, &other, &[QUESTION, "(mila@gpu-box) Password: "], 255, "Permission denied, please try again.", false);
    let no = m.connect(ask(true)).unwrap();
    assert_eq!((no.state, no.user.as_deref()), (State::WrongPassword, Some("mila")));
    assert_eq!(m.host().given().len(), 1);
    // The same with only one way to sign in.
    run(&m, &other, &[QUESTION], 255, "mila@gpu-box: Permission denied (publickey,password).", false);
    assert_eq!(m.connect(ask(true)).unwrap().state, State::WrongPassword);
    assert!(m.host().files().is_empty());
    assert!(m.labels().is_empty());
    assert!(!traces(&m).contains(PASSWORD) && !format!("{no:?}").contains(PASSWORD));
}

#[test]
fn a_changed_key_stops_everything_whatever_was_confirmed() {
    let (m, other) = setup(Other { changed: true, ..Other::default() });
    let stop = m.connect(yes(true)).unwrap();
    assert_eq!(stop.state, State::ChangedKey);
    assert!(stop.fingerprint.is_none(), "nothing to say yes to");
    assert!(stop.text.contains("sent no password"));
    assert_eq!(stop.command.as_deref(), Some("ssh-keygen -R gpu-box"));
    // Never a command for another computer than the one that was meant.
    let meant = There { target: "mila@attic".into(), port: None, suggested: String::new(), label: None, saved: false, here: String::new() };
    m.host().push_run(out(0, "user mila\nhostname attic\nport 22\n", ""));
    assert_eq!(m.told(&meant, Cause::ChangedKey, CHANGED).command, None);
    assert!(password_runs(&m).is_empty());

    // It can also change between the yes and the password.
    *other.lock().unwrap() = Other { print: "SHA256:another", ..Other::default() };
    let again = m.connect(yes(true)).unwrap();
    assert_eq!((again.state, again.fingerprint.as_deref()), (State::NewKey, Some("SHA256:another")));
    assert!(again.text.contains("another key than a moment ago"));
    assert!(password_runs(&m).is_empty() && m.host().given().is_empty());
}

#[test]
fn eva_answers_no_other_question() {
    for (prompt, stderr, part) in [
        ("Enter passphrase for key '/home/user/.ssh/id_ed25519': ", "", "other than the password"),
        ("Are you sure you want to continue connecting (yes/no/[fingerprint])? ", "", "other than the password"),
        ("mila@jump-box's password: ", "", "on the way to gpu-box"),
        ("(mila@gpu-box) Verification code: ", "Verification code", "second step"),
    ] {
        let (m, other) = setup(Other { known: true, ..Other::default() });
        run(&m, &other, &[prompt, QUESTION], 255, stderr, false);
        let stop = m.connect(ask(true)).unwrap();
        assert_eq!(stop.state, State::Line, "{prompt}");
        assert!(stop.text.contains(part), "{prompt}: {}", stop.text);
        assert!(m.host().given().is_empty(), "{prompt}");
    }
    // A second step after a right password.
    for (prompts, stderr) in [
        (vec![QUESTION, "(mila@gpu-box) Verification code: "], ""),
        (vec![QUESTION], "Authenticated using \"password\" with partial success."),
    ] {
        let (m, other) = setup(Other { known: true, ..Other::default() });
        run(&m, &other, &prompts, 255, stderr, false);
        let stop = m.connect(ask(true)).unwrap();
        assert!(stop.text.contains("second step"), "{}", stop.text);
        assert!(stop.line.unwrap().contains("ssh-ed25519 AAAAeva"));
    }
}

#[test]
fn a_computer_without_passwords_gets_a_line_to_paste() {
    let (m, other) = setup(Other { known: true, methods: "publickey", ..Other::default() });
    let show = m.connect(ask(true)).unwrap();
    assert_eq!(show.state, State::Line);
    assert_eq!(show.text, "gpu-box takes no passwords. Go to gpu-box, not this computer, and do this:");
    assert_eq!(show.steps, ["Open a terminal there as mila.", "Paste the line and press Enter.", "When it says Done, come back. Eva goes on by herself."]);
    assert_eq!((show.on.as_deref(), show.program), (Some("gpu-box"), Some("a terminal")));
    assert!(show.line.as_deref().unwrap().contains("umask 077;"));
    assert!(show.carry.unwrap().contains("holds no secret"), "it says how the line gets there");
    assert!(show.later.unwrap().contains("whoami"), "and what to do when nothing happens");
    assert!(m.host().given().is_empty() && m.labels().is_empty());
    // It was pasted there, and the person tries again.
    other.lock().unwrap().key = true;
    assert_eq!(m.connect(ask(false)).unwrap().state, State::Connected);
    assert!(m.system("mila@gpu-box").unwrap().own_key);

    // Asked for by the person, and by an ssh that is too old for the other way.
    for (ssh, line) in [("OpenSSH_10.0p2", true), ("OpenSSH_8.2p1 Ubuntu", false)] {
        let (m, _) = setup(Other { known: true, ssh, ..Other::default() });
        let show = m.connect(Request { line, ..ask(!line) }).unwrap();
        assert!(show.state == State::Line && show.line.is_some(), "{ssh}");
    }
    assert!(asks_programs("OpenSSH_for_Windows_9.5p1, LibreSSL 3.8") && asks_programs("OpenSSH_8.4p1"));
    assert!(!asks_programs("OpenSSH_7.9p1") && !asks_programs("something else"));
}

#[test]
fn windows_is_known_before_the_sign_in() {
    let (m, other) = setup(Other { banner: "OpenSSH_for_Windows_9.5", ..Other::default() });
    let first = m.connect(ask(false)).unwrap();
    assert_eq!(first.command.as_deref(), Some(r"ssh-keygen -lf C:\ProgramData\ssh\ssh_host_ed25519_key.pub"));
    run(&m, &other, &[QUESTION], 0, "", true);
    assert_eq!(m.connect(yes(true)).unwrap().state, State::Connected);
    let sent = password_runs(&m)[0].last().unwrap().clone();
    assert!(sent.starts_with("powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand "));
    // cmd.exe takes 8191 characters in one line.
    assert!(sent.len() < 8000, "{}", sent.len());
    assert!(m.windows("mila@gpu-box"));
    assert_eq!(m.system("mila@gpu-box").unwrap().system.as_deref(), Some("Windows 11"));

    let key = "ssh-ed25519 AAAAeva eva-1234";
    let add = win_pairing_script(key).unwrap();
    for part in ["$line -cmatch ", "$Matches[1]+' '+$Matches[2]) -ceq $same", "Add-Content", "$b[-1] -ne 10", "if ($new -and $admin) { icacls $file /inheritance:r /grant '*S-1-5-32-544:F' /grant '*S-1-5-18:F'"] {
        assert!(add.contains(part), "{part}");
    }
    assert!(!add.contains("Set-Content"), "other keys stay as they are");
    let take = win_revoke_script(Some(key), "1234", Some("laptop"), WIN_KEY_FILE).unwrap();
    assert!(take.contains("$kd -ceq $key") && !take.contains("-notmatch") && !take.contains("-Encoding ascii") && !take.contains("eva-machine:1234"));
    let take_tag = win_revoke_script(None, "1234", Some("laptop"), WIN_KEY_FILE).unwrap();
    assert!(take_tag.contains("'eva-1234-laptop'") && take_tag.contains("$cm -ceq $tag") && !take_tag.contains("eva-machine:1234"));
}

#[test]
fn the_key_is_proven_and_a_refusal_is_said() {
    let (m, other) = setup(Other { known: true, ..Other::default() });
    run(&m, &other, &[QUESTION], 0, "", false);
    let not = m.connect(ask(true)).unwrap();
    assert_eq!(not.state, State::Failed);
    assert!(not.text.contains("does not accept it"), "{}", not.text);
    assert!(m.labels().is_empty());
    run(&m, &other, &[QUESTION], 1, "disk full", false);
    let full = m.connect(ask(true)).unwrap();
    assert!(full.state == State::Line && full.text.contains("could not be written"));
}

#[test]
fn a_saved_computer_signs_in_again_under_its_name() {
    let (m, other) = setup(Other { known: true, ..Other::default() });
    m.save_with_port("attic", "mila@gpu-box", Some(2222)).unwrap();
    let again = |password| Request { address: "mila@gpu-box", user: "", again: true, ..ask(password) };
    assert_eq!(m.connect(again(false)).unwrap().state, State::SignIn);
    run(&m, &other, &[QUESTION], 0, "", true);
    assert_eq!(m.connect(again(true)).unwrap().state, State::Connected);
    assert_eq!(m.labels()["mila@gpu-box"], "attic");
    assert_eq!(m.port("mila@gpu-box"), Some(2222));
    let gone = Request { address: "mila@other", ..again(false) };
    assert!(m.connect(gone).unwrap_err().message().contains("no longer saved"));
}

#[test]
fn a_computer_that_cannot_be_reached_has_a_reason_of_its_own() {
    for (said, state, part) in [
        ("ssh: connect to host gpu-box port 22: Connection refused", State::SshOff, "SSH is switched off there"),
        ("ssh: connect to host gpu-box port 22: Operation timed out", State::NoAnswer, "does not answer"),
        ("ssh: Could not resolve hostname gpu-box: not known", State::NameNotFound, "No computer named gpu-box"),
        ("kex_exchange_identification: Connection closed by remote host", State::Failed, "Connection closed"),
        ("debug1: kex_exchange_identification: banner line 0: Not allowed at this time\nkex_exchange_identification: read: Connection reset by peer", State::Paused, "Wait a minute"),
    ] {
        let m = Machines::new("/fake-data", FakeHost::new());
        m.host().push_run(out(255, "", said));
        let no = m.connect(ask(true)).unwrap();
        assert_eq!(no.state, state);
        assert!(no.text.contains(part), "{}", no.text);
    }
    let m = Machines::new("/fake-data", FakeHost::new());
    m.host().push_run(Err(CommandError::NotFound));
    assert_eq!(m.connect(ask(true)).unwrap().state, State::NoSsh);
}

/// The two POSIX lines, run by the shells people have, against a list with other keys.
#[cfg(unix)]
#[test]
fn the_lines_for_linux_and_macos_keep_every_other_key() {
    let home = std::env::temp_dir().join(format!("eva-keys-{}", std::process::id()));
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let list = home.join(".ssh/authorized_keys");
    let key = "ssh-ed25519 AAAAeva eva-1234";
    // The last line has no end, as editors leave it.
    let copy = home.join(".ssh/authorized_keys.before-eva");
    let others = "# my keys\nssh-rsa AAAAold me@example.com\nssh-ed25519 AAAAother it's mine";
    std::fs::write(&list, others).unwrap();
    let shells = ["/bin/sh", "/bin/bash", "/bin/zsh", "/bin/dash", "/bin/tcsh", "/usr/bin/fish"];
    let sh = |shell: &str, line: &str| {
        let done = std::process::Command::new(shell).args(["-c", line]).env("HOME", &home).status().unwrap();
        assert!(done.success(), "{shell}");
    };
    for shell in shells.into_iter().filter(|s| Path::new(s).exists()) {
        // Twice: a key is added once.
        sh(shell, &for_any_shell(&posix_pairing_line(key).unwrap()));
        sh(shell, &for_any_shell(&posix_pairing_line(key).unwrap()));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\n{key}\n"), "{shell}");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), others, "{shell}: the list as it was before");
        sh(shell, &for_any_shell(&posix_revoke_key_command(Some(key), "1234", None)));
        assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\n"), "{shell}");
        assert!(!copy.exists(), "{shell}: backup goes when no Eva key remains");
        std::fs::write(&list, others).unwrap();
    }
    // The first copy stays, a key with another remark is the same key, and each key is found by the
    // key alone when it goes.
    let with_plus = "ssh-ed25519 AAAA+b/c.d eva-5678";
    sh("/bin/sh", &posix_pairing_line(key).unwrap());
    sh("/bin/sh", &posix_pairing_line(with_plus).unwrap());
    sh("/bin/sh", &posix_pairing_line("ssh-ed25519 AAAA+b/c.d eva-other").unwrap());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\n{key}\n{with_plus}\n"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), others);
    sh("/bin/sh", &posix_revoke_key_command(Some("ssh-ed25519 AAAA+b/c.d eva-old"), "1234", None));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\n{key}\n"));

    // Several computers can add their keys in the same moment.
    std::fs::remove_file(&copy).unwrap();
    std::thread::scope(|all| for i in 0..12 {
        let sh = &sh;
        all.spawn(move || {
            sh(
                "/bin/sh",
                &posix_pairing_line(&format!("ssh-ed25519 AAAAk{i} eva-{i}")).unwrap(),
            )
        });
    });
    let now = std::fs::read_to_string(&list).unwrap();
    assert!((0..12).all(|i| now.lines().any(|l| l == format!("ssh-ed25519 AAAAk{i} eva-{i}"))), "{now}");
    assert!(std::fs::read_to_string(&copy).unwrap().starts_with(others));
    assert_eq!(std::fs::read_dir(home.join(".ssh")).unwrap().count(), 2, "nothing is left over");

    // The line that a person pastes says when it is done, and when it was the wrong account.
    let me = std::process::Command::new("id").arg("-un").output().unwrap();
    let me = String::from_utf8(me.stdout).unwrap().trim().to_owned();
    let says = |user: &str| {
        let line = Pasted { key, user, here: "it's laptop", kind: "ed25519" }.line(false).unwrap();
        let out = std::process::Command::new("/bin/sh").args(["-c", &line]).env("HOME", &home).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(says(&me).ends_with("Done. Go back to it's laptop.\n"), "{}", says(&me));
    let other = says("somebody");
    assert!(!other.contains("Done.") && other.contains(&format!("in the account {me} now, but it's laptop signs in as somebody.")), "{other}");
    let _ = std::fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn revoking_the_last_eva_key_removes_the_posix_backup_and_never_takes_another_computers_key() {
    let home = std::env::temp_dir().join(format!("eva-d1-d2-posix-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let list = home.join(".ssh/authorized_keys");
    let copy = home.join(".ssh/authorized_keys.before-eva");
    let others = "# my keys\nssh-rsa AAAAold me@example.com\nssh-ed25519 AAAAother it's mine";
    let id = "0123456789abcdef";
    let mine = format!("ssh-ed25519 AAAAkeyOne eva-{id}-laptop");
    let prefix_other = format!("ssh-ed25519 AAAAkeyOne2 eva-{id}-desktop");
    let studio_named = format!("ssh-ed25519 AAAAkeyTwo eva-{id}-studio");
    let studio_old = format!("ssh-ed25519 AAAAkeyThree eva-{id}");
    let studio_legacy = format!("ssh-ed25519 AAAAkeyFour eva-machine:{id}");
    std::fs::write(&list, others).unwrap();

    let sh = |line: &str| {
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", line])
            .env("HOME", &home)
            .output()
            .unwrap();
        assert!(out.status.success(), "sh failed: {}", String::from_utf8_lossy(&out.stderr));
    };

    // Removing the only Eva key removes .before-eva; removing a second time is no error.
    sh(&posix_pairing_line(&mine).unwrap());
    assert!(copy.exists(), "backup copy must exist after adding first Eva key");
    sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert!(!copy.exists(), "backup copy should be removed when no Eva key remains and all backup lines are still in the list");
    sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\n"));

    // With a second Eva key left (new, older eva-<id>, or older eva-machine:<id>), .before-eva stays.
    for second in [&studio_named, &studio_old, &studio_legacy] {
        std::fs::write(&list, others).unwrap();
        let _ = std::fs::remove_file(&copy);
        sh(&posix_pairing_line(&mine).unwrap());
        sh(&posix_pairing_line(second).unwrap());
        sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
        let left = std::fs::read_to_string(&list).unwrap();
        assert!(!left.contains(&mine), "own key removed");
        assert!(left.contains(second), "other Eva key must stay: {left}");
        assert!(copy.exists(), "backup copy must stay while another Eva key ({second}) remains");
    }

    // A list that lost a line from .before-eva keeps .before-eva.
    std::fs::write(&list, others).unwrap();
    let _ = std::fs::remove_file(&copy);
    sh(&posix_pairing_line(&mine).unwrap());
    std::fs::write(&list, format!("# my keys\nssh-rsa AAAAold me@example.com\n{mine}\n")).unwrap();
    sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert!(copy.exists(), "backup copy must stay when a line from it is no longer in the list");

    // Prefix-similar key and legacy shared-tag keys stay untouched when own public key is known.
    let _ = std::fs::remove_file(&copy);
    std::fs::write(&list, format!("{others}\n{mine}\n{prefix_other}\n{studio_legacy}\n")).unwrap();
    sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    let left = std::fs::read_to_string(&list).unwrap();
    assert!(!left.contains(&mine));
    assert!(left.contains(&prefix_other), "prefix-similar key must stay: {left}");
    assert!(left.contains(&studio_legacy), "legacy shared-tag key must stay: {left}");

    // Without a public key, only this computer's own tag is removed (not prefix or shared tags).
    let laptop2 = format!("ssh-ed25519 AAAAkeyFive eva-{id}-laptop2");
    std::fs::write(&list, format!("{others}\n{mine}\n{laptop2}\n{studio_old}\n{studio_legacy}\n")).unwrap();
    sh(&posix_revoke_key_command(None, id, Some("laptop")));
    let left = std::fs::read_to_string(&list).unwrap();
    assert!(!left.contains(&mine), "own tag removed");
    assert!(left.contains(&laptop2), "laptop2 must not match laptop: {left}");
    assert!(left.contains(&studio_old), "bare eva-<id> must stay: {left}");
    assert!(left.contains(&studio_legacy), "eva-machine:<id> must stay: {left}");

    // Without a public key or computer name, nothing is removed.
    let before = std::fs::read_to_string(&list).unwrap();
    sh(&posix_revoke_key_command(None, id, None));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), before);

    let run_sh = |line: &str| {
        std::process::Command::new("/bin/sh")
            .args(["-c", line])
            .env("HOME", &home)
            .output()
            .unwrap()
    };

    // Fails closed when authorized_keys is a symbolic link (valid or dangling).
    let target_file = home.join("real_authorized_keys");
    let target_content = format!("{others}\n{mine}\n");
    std::fs::write(&target_file, &target_content).unwrap();
    std::fs::write(&copy, others).unwrap();
    std::fs::remove_file(&list).unwrap();
    std::os::unix::fs::symlink(&target_file, &list).unwrap();
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert!(std::fs::symlink_metadata(&list).unwrap().file_type().is_symlink(), "symlink must stay a symlink");
    assert_eq!(std::fs::read_to_string(&target_file).unwrap(), target_content, "symlink target must stay untouched");
    assert!(copy.exists(), "backup copy must stay when list is a symlink");

    // Dangling authorized_keys symlink also fails closed.
    std::fs::remove_file(&target_file).unwrap();
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert!(copy.exists(), "backup copy must stay when list is a dangling symlink");

    // Removing when the list is missing is no error and keeps .before-eva.
    std::fs::remove_file(&list).unwrap();
    std::fs::write(&copy, others).unwrap();
    sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert!(copy.exists(), "backup copy stays when list is missing");

    let _ = std::fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn posix_revoke_preserves_comments_options_case_utf8_and_fails_closed_on_links_or_ambiguity() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let home = std::env::temp_dir().join(format!("eva-revoke-hardening-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let list = home.join(".ssh/authorized_keys");
    let copy = home.join(".ssh/authorized_keys.before-eva");
    let id = "0123456789abcdef";
    let mine = format!("ssh-ed25519 AAAAkeyOne eva-{id}-laptop");
    let wrong_case = format!("ssh-ed25519 AAAAkeyone eva-{id}-laptop");
    let in_hash_comment = format!("# {mine}");
    let in_key_comment = format!("ssh-rsa AAAAother note about {mine}");
    let in_quoted_opt = format!(
        "command=\"echo \\\"ssh-ed25519 AAAAkeyOne\\\"\",no-pty ssh-rsa AAAAopt me@example.com"
    );
    let non_ascii = "ssh-ed25519 AAAAutf8 remark-caf\u{00e9}-\u{65e5}\u{672c}\u{8a9e}";
    let mine_with_opts = format!("from=\"192.0.2.10\",restrict {mine}");

    let run_sh = |line: &str| {
        std::process::Command::new("/bin/sh")
            .args(["-c", line])
            .env("HOME", &home)
            .output()
            .unwrap()
    };

    // 1) Key string in comments, quoted options, wrong case, and non-ASCII remarks all stay;
    //    only the actual key line (even with leading options) is removed.
    let initial = format!(
        "{in_hash_comment}\n{wrong_case}\n{in_key_comment}\n{in_quoted_opt}\n{non_ascii}\n{mine_with_opts}\n"
    );
    std::fs::write(&list, &initial).unwrap();
    let out = run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let remaining = std::fs::read_to_string(&list).unwrap();
    assert_eq!(
        remaining,
        format!("{in_hash_comment}\n{wrong_case}\n{in_key_comment}\n{in_quoted_opt}\n{non_ascii}\n")
    );

    // 2) No match must NOT rewrite authorized_keys (inode and bytes stay identical).
    let before_ino = std::fs::metadata(&list).unwrap().ino();
    let out = run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::metadata(&list).unwrap().ino(), before_ino, "no-match revoke must not rewrite file");
    assert_eq!(std::fs::read_to_string(&list).unwrap(), remaining);

    // 3) Malformed single-word public key fails closed and never falls back to tag or matches key type.
    let out = run_sh(&posix_revoke_key_command(Some("ssh-ed25519"), id, Some("laptop")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::metadata(&list).unwrap().ino(), before_ino);
    assert_eq!(std::fs::read_to_string(&list).unwrap(), remaining);

    // 4) Tag-only revoke does not match tag inside another key's multi-word comment or # comment,
    //    and fails closed when two distinct keys share the same computer tag (ambiguity).
    let dup_a = format!("ssh-ed25519 AAAAdupA eva-{id}-laptop");
    let dup_b = format!("ssh-ed25519 AAAAdupB eva-{id}-laptop");
    let ambig = format!("{in_hash_comment}\n{in_key_comment}\n{dup_a}\n{dup_b}\n");
    std::fs::write(&list, &ambig).unwrap();
    std::fs::write(&copy, &in_key_comment).unwrap();
    let out = run_sh(&posix_revoke_key_command(None, id, Some("laptop")));
    assert!(!out.status.success(), "ambiguous tag match must fail closed");
    assert_eq!(std::fs::read_to_string(&list).unwrap(), ambig);
    assert!(copy.exists(), "backup stays on ambiguous revoke");

    // Unique tag-only revoke removes only the exact key line, keeping comments that mention the tag.
    let unique = format!("{in_hash_comment}\n{in_key_comment}\n{dup_a}\n");
    std::fs::write(&list, &unique).unwrap();
    let out = run_sh(&posix_revoke_key_command(None, id, Some("laptop")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{in_hash_comment}\n{in_key_comment}\n"));

    // 5) Loose .before-eva is closed on pairing even when the key already exists, and on revoke when kept.
    let other_eva = format!("ssh-ed25519 AAAAsecond eva-{id}-studio");
    std::fs::write(&list, format!("{non_ascii}\n{mine}\n{other_eva}\n")).unwrap();
    std::fs::write(&copy, non_ascii).unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = run_sh(&posix_pairing_line(&mine).unwrap());
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o077, 0, "pairing closes loose backup even if key exists");

    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(copy.exists(), "backup stays while another Eva key remains");
    assert_eq!(std::fs::metadata(&copy).unwrap().permissions().mode() & 0o077, 0, "revoke closes loose backup when kept");

    // 6) Symlink .before-eva (valid or dangling) fails closed without deleting or touching target.
    let backup_target = home.join("other_file");
    std::fs::write(&backup_target, non_ascii).unwrap();
    std::fs::set_permissions(&backup_target, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::remove_file(&copy).unwrap();
    std::os::unix::fs::symlink(&backup_target, &copy).unwrap();
    std::fs::write(&list, format!("{non_ascii}\n{mine}\n")).unwrap();
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert!(std::fs::symlink_metadata(&copy).unwrap().file_type().is_symlink(), "backup symlink must stay");
    assert_eq!(std::fs::metadata(&backup_target).unwrap().permissions().mode() & 0o777, 0o644, "symlink target mode untouched");
    assert_eq!(std::fs::read_to_string(&backup_target).unwrap(), non_ascii);

    // 7) Unreadable .before-eva is never deleted (skip chmod-000 assertion only if running as root).
    std::fs::remove_file(&copy).unwrap();
    std::fs::write(&copy, non_ascii).unwrap();
    std::fs::write(&list, format!("{non_ascii}\n{mine}\n")).unwrap();
    std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o000)).unwrap();
    let can_read = std::fs::read(&copy).is_ok();
    if !can_read {
        assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
        assert!(copy.exists(), "unreadable backup must never be deleted");
    }
    let _ = std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o600));
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn posix_pairing_line_rejects_invalid_keys_and_avoids_tcsh_and_fish_hazards() {
    for bad in [
        "",
        "   ",
        "ssh-ed25519",
        "# ssh-ed25519 AAAAkey",
        "not-a-key AAAAkey",
        "from=\"192.0.2.10\" ssh-ed25519 AAAAkey",
        "ssh-ed25519 AAAAkey\nssh-ed25519 AAAAevil",
        "ssh-ed25519 AAAAkey\r",
        "ssh-ed25519 AAAAkey\0",
    ] {
        assert!(posix_pairing_line(bad).is_err(), "must reject invalid key: {bad:?}");
    }
    assert!(
        Pasted { key: "ssh-ed25519", user: "mila", here: "laptop", kind: "ed25519" }
            .line(false)
            .is_err(),
        "pasted line must fail cleanly for invalid key"
    );

    let id = "0123456789abcdef";
    let key = format!("ssh-ed25519 AAAAkeyOne eva-{id}-laptop");
    let pair = posix_pairing_line(&key).unwrap();
    let pasted = Pasted { key: &key, user: "mila", here: "laptop", kind: "ed25519" }
        .line(false)
        .unwrap();
    let revoke = posix_revoke_key_command(Some(&key), id, Some("laptop"));

    for script in [&pair, &pasted, &revoke] {
        assert!(!script.contains('!'), "must not contain ! (tcsh history expansion): {script}");
        assert!(!script.contains("\\\\"), "must not contain \\\\ inside single-quoted fish script: {script}");
    }
    assert!(
        !pair.contains("touch ") && !pair.contains("grep ") && !pair.contains(".$$"),
        "pairing line must not touch, grep, or use .$$ backup: {pair}"
    );
}

#[cfg(unix)]
#[test]
fn posix_pairing_and_revoke_fail_closed_on_links_special_files_and_preserve_existing_options() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let home = std::env::temp_dir().join(format!("eva-pair-hardening-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let ssh_dir = home.join(".ssh");
    let list = ssh_dir.join("authorized_keys");
    let copy = ssh_dir.join("authorized_keys.before-eva");
    let id = "0123456789abcdef";
    let mine = format!("ssh-ed25519 AAAAkeyOne eva-{id}-laptop");
    let second = format!("ssh-ed25519 AAAAkeyTwo eva-{id}-studio");
    let others = "# my keys\nssh-rsa AAAAold me@example.com";

    let run_sh = |line: &str| {
        std::process::Command::new("/bin/sh")
            .args(["-c", line])
            .env("HOME", &home)
            .output()
            .unwrap()
    };

    // 1) Dangling symlink authorized_keys: fails closed before touching or creating the target.
    std::fs::create_dir_all(&ssh_dir).unwrap();
    let dangling_ak = home.join("dangling_ak");
    std::os::unix::fs::symlink(&dangling_ak, &list).unwrap();
    let pair_cmd = posix_pairing_line(&mine).unwrap();
    assert!(!run_sh(&pair_cmd).status.success(), "dangling authorized_keys symlink must fail");
    assert!(!dangling_ak.exists(), "dangling target must not be created");
    assert!(std::fs::symlink_metadata(&list).unwrap().file_type().is_symlink());
    assert!(!copy.exists());
    assert_eq!(std::fs::read_dir(&ssh_dir).unwrap().count(), 1, "no temp files left behind");

    // Pasted wrapper reports failure cleanly instead of continuing when pairing fails closed.
    let pasted = Pasted { key: &mine, user: "mila", here: "laptop", kind: "ed25519" }
        .line(false)
        .unwrap();
    let pasted_out = run_sh(&pasted);
    assert!(!pasted_out.status.success());
    let pasted_stdout = String::from_utf8_lossy(&pasted_out.stdout);
    assert!(
        pasted_stdout.contains("The key could not be written. Nothing else was changed."),
        "{pasted_stdout}"
    );
    assert!(!dangling_ak.exists());

    // 2) Valid symlink authorized_keys: fails closed without modifying target or permissions.
    let real_ak = home.join("real_ak");
    std::fs::write(&real_ak, others).unwrap();
    std::fs::set_permissions(&real_ak, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::remove_file(&list).unwrap();
    std::os::unix::fs::symlink(&real_ak, &list).unwrap();
    assert!(!run_sh(&pair_cmd).status.success(), "symlink authorized_keys must fail");
    assert_eq!(std::fs::read_to_string(&real_ak).unwrap(), others);
    assert_eq!(std::fs::metadata(&real_ak).unwrap().permissions().mode() & 0o777, 0o644);
    assert!(!copy.exists());
    assert_eq!(std::fs::read_dir(&ssh_dir).unwrap().count(), 1);

    // 3) Dangling and valid symlink .before-eva: both pairing and revoke fail closed without mutating list or target.
    std::fs::remove_file(&list).unwrap();
    let list_with_mine = format!("{others}\n{mine}\n");
    std::fs::write(&list, &list_with_mine).unwrap();
    let dangling_copy = home.join("dangling_copy");
    std::os::unix::fs::symlink(&dangling_copy, &copy).unwrap();
    assert!(!run_sh(&posix_pairing_line(&second).unwrap()).status.success());
    assert!(!run_sh(&pair_cmd).status.success(), "no-op pairing must still reject dangling backup symlink");
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert!(!dangling_copy.exists(), "dangling backup target must not be created");
    assert!(std::fs::symlink_metadata(&copy).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), list_with_mine);

    let real_copy = home.join("real_copy");
    std::fs::write(&real_copy, others).unwrap();
    std::fs::set_permissions(&real_copy, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::remove_file(&copy).unwrap();
    std::os::unix::fs::symlink(&real_copy, &copy).unwrap();
    assert!(!run_sh(&posix_pairing_line(&second).unwrap()).status.success());
    assert!(!run_sh(&pair_cmd).status.success(), "no-op pairing must reject valid backup symlink");
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert_eq!(std::fs::read_to_string(&real_copy).unwrap(), others);
    assert_eq!(std::fs::metadata(&real_copy).unwrap().permissions().mode() & 0o777, 0o644);
    assert_eq!(std::fs::read_to_string(&list).unwrap(), list_with_mine);

    // 4) Symlink .ssh parent (valid and dangling) and non-directory .ssh: both pairing and revoke fail closed.
    let _ = std::fs::remove_dir_all(&ssh_dir);
    let real_ssh = home.join("real_ssh");
    std::fs::create_dir_all(&real_ssh).unwrap();
    let real_ssh_ak = real_ssh.join("authorized_keys");
    std::fs::write(&real_ssh_ak, &list_with_mine).unwrap();
    std::os::unix::fs::symlink(&real_ssh, &ssh_dir).unwrap();
    assert!(!run_sh(&posix_pairing_line(&second).unwrap()).status.success());
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert_eq!(std::fs::read_to_string(&real_ssh_ak).unwrap(), list_with_mine);

    std::fs::remove_file(&ssh_dir).unwrap();
    let missing_ssh = home.join("missing_ssh");
    std::os::unix::fs::symlink(&missing_ssh, &ssh_dir).unwrap();
    assert!(!run_sh(&pair_cmd).status.success(), "dangling .ssh symlink must fail pairing");
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert!(!missing_ssh.exists(), "dangling .ssh target must not be created");

    std::fs::remove_file(&ssh_dir).unwrap();
    std::fs::write(&ssh_dir, "not a dir").unwrap();
    assert!(!run_sh(&pair_cmd).status.success(), "non-directory .ssh must fail pairing");
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    assert_eq!(std::fs::read_to_string(&ssh_dir).unwrap(), "not a dir");

    // 5) Special files (directory or FIFO) at authorized_keys or .before-eva fail closed without hanging.
    std::fs::remove_file(&ssh_dir).unwrap();
    std::fs::create_dir_all(&list).unwrap();
    assert!(!run_sh(&pair_cmd).status.success(), "directory authorized_keys must fail");
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
    std::fs::remove_dir(&list).unwrap();
    if matches!(
        std::process::Command::new("mkfifo").arg(&list).status(),
        Ok(s) if s.success()
    ) {
        assert!(!run_sh(&pair_cmd).status.success(), "FIFO authorized_keys must fail without reading");
        assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success());
        std::fs::remove_file(&list).unwrap();
    }
    std::fs::write(&list, &list_with_mine).unwrap();
    std::fs::create_dir_all(&copy).unwrap();
    assert!(!run_sh(&posix_pairing_line(&second).unwrap()).status.success(), "directory .before-eva must fail pairing");
    assert!(!run_sh(&posix_revoke_key_command(Some(&mine), id, Some("laptop"))).status.success(), "directory .before-eva must fail revoke");
    assert_eq!(std::fs::read_to_string(&list).unwrap(), list_with_mine);
    std::fs::remove_dir(&copy).unwrap();

    // 6) Existing key with OpenSSH options: idempotent no-op, no unrestricted duplicate, does not touch list.
    let in_hash_comment = format!("# {mine}");
    let in_remark = format!("ssh-rsa AAAAother note about {mine}");
    let in_quoted_opt =
        "command=\"echo \\\"ssh-ed25519 AAAAkeyOne\\\"\",no-pty ssh-rsa AAAAopt me@example.com";
    let with_options =
        "from=\"192.0.2.10\",command=\"echo \\\"hi\\\"\",restrict ssh-ed25519 AAAAkeyOne old-remark";
    let existing_with_opts = format!("{in_hash_comment}\n{in_remark}\n{in_quoted_opt}\n{with_options}\n");
    std::fs::write(&list, &existing_with_opts).unwrap();
    let _ = std::process::Command::new("touch")
        .args(["-t", "202001010000"])
        .arg(&list)
        .status();
    let before_ino = std::fs::metadata(&list).unwrap().ino();
    let before_mtime = std::fs::metadata(&list).unwrap().modified().unwrap();
    let out = run_sh(&pair_cmd);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), existing_with_opts, "must not add unrestricted duplicate");
    assert_eq!(std::fs::metadata(&list).unwrap().ino(), before_ino, "no-op must not rewrite list");
    assert_eq!(
        std::fs::metadata(&list).unwrap().modified().unwrap(),
        before_mtime,
        "no-op must not touch list mtime"
    );
    assert!(!copy.exists(), "no-op must not create backup");

    // 7) Key mentioned only in comments/options or as a prefix of another key is NOT treated as present;
    //    backup is created privately (0600) even when authorized_keys had loose 0644 rights, and kept on later adds.
    let prefix_other = format!("ssh-ed25519 AAAAkeyOne2 eva-{id}-other");
    let without_mine = format!("{in_hash_comment}\n{in_remark}\n{in_quoted_opt}\n{prefix_other}");
    std::fs::write(&list, &without_mine).unwrap();
    std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = run_sh(&pair_cmd);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{without_mine}\n{mine}\n"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), without_mine);
    assert_eq!(
        std::fs::metadata(&copy).unwrap().permissions().mode() & 0o077,
        0,
        "first backup must be private even when source list was 0644"
    );
    assert_eq!(std::fs::read_dir(&ssh_dir).unwrap().count(), 2, "temp backup file must be cleaned up");

    // Adding a second key must keep the first backup untouched.
    let out = run_sh(&posix_pairing_line(&second).unwrap());
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), without_mine);
    assert_eq!(std::fs::read_dir(&ssh_dir).unwrap().count(), 2);

    // 8) Creating .ssh and authorized_keys from scratch sets private permissions and leaves no empty backup.
    let _ = std::fs::remove_dir_all(&ssh_dir);
    let out = run_sh(&pair_cmd);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{mine}\n"));
    assert_eq!(std::fs::metadata(&list).unwrap().permissions().mode() & 0o077, 0);
    assert!(!copy.exists());

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn windows_scripts_keep_backup_rights_and_only_revoke_the_known_key() {
    let id = "0123456789abcdef";
    let mine = format!("ssh-ed25519 AAAAkeyOne eva-{id}-laptop");
    let add = win_pairing_script(&mine).unwrap();
    assert!(add.contains("Get-Acl") && add.contains("Set-Acl"), "win_pairing_script must copy ACLs to .before-eva: {add}");
    assert!(add.contains("[IO.FileStream]::new("), "win_pairing_script must create .before-eva with ACLs in one step: {add}");
    assert!(add.contains("ReparsePoint") && add.contains("Get-Item -LiteralPath $path -Force") && add.contains("Check-KeyFile $copy"), "win_pairing_script must reject links: {add}");
    assert!(add.contains("[IO.File]::ReadLines($file)") && add.contains("[IO.File]::ReadAllBytes($file)"), "win_pairing_script must read UTF-8 and preserve the original bytes: {add}");
    assert!(crate::identity::win_pairing_line(&mine).unwrap().len() < 8000);
    assert!(win_pairing_script("ssh-ed25519").is_err(), "malformed key rejected");
    let realistic = format!("ssh-ed25519 {} eva-{id}-laptop", "A".repeat(68));
    let line = Pasted { key: &realistic, user: "user", here: "laptop", kind: "ed25519" }.line(true).unwrap();
    assert!(line.len() < 8000, "the whole line needs {} characters", line.len());
    assert!(add.contains("-cmatch") && add.contains("-ceq"), "a key with options must be matched by its exact fields");
    for invalid in ["bogus AAAA", "# ssh-ed25519 AAAA", "ssh-ed25519 AAAA\nssh-ed25519 BBBB"] {
        assert!(win_pairing_script(invalid).is_err());
    }


    let take = win_revoke_script(Some(&mine), id, Some("laptop"), WIN_KEY_FILE).unwrap();
    assert!(take.contains("$line -cmatch $kl"), "win_revoke_script must parse key fields: {take}");
    assert!(take.contains("$kd -ceq $key"), "win_revoke_script must match key case-sensitively: {take}");
    assert!(!take.contains("-notmatch"), "win_revoke_script must not use case-insensitive -notmatch: {take}");
    assert!(!take.contains("-Encoding ascii") && !take.contains("Set-Content"), "win_revoke_script must not rewrite with ASCII: {take}");
    assert!(take.contains("UTF8Encoding]::new($false, $true)") && take.contains("WriteAllLines"), "win_revoke_script must preserve UTF-8 remarks: {take}");
    assert!(take.contains("if ($matched -gt 0)"), "win_revoke_script must not rewrite without a match: {take}");
    assert!(take.contains("ReparsePoint") && take.contains("Directory"), "win_revoke_script must fail closed on links: {take}");
    assert!(take.contains("$seen.Count -gt 1"), "win_revoke_script must fail closed on ambiguous tag: {take}");
    assert!(!take.contains(&format!("eva-machine:{id}")), "win_revoke_script with known key must not match shared tag: {take}");
    assert!(!take.contains(&format!("eva-{id}-laptop")), "win_revoke_script with known key must not match tag: {take}");
    assert!(take.contains(".before-eva") && take.contains("Remove-Item -LiteralPath $copy"), "win_revoke_script must handle .before-eva cleanup: {take}");
    assert!(take.contains("Set-Acl -LiteralPath $copy"), "win_revoke_script must tighten .before-eva when kept: {take}");
    assert!(crate::identity::win_encoded_command(&take).len() < 8000);

    let take_tag = win_revoke_script(None, id, Some("laptop"), WIN_KEY_FILE).unwrap();
    assert!(take_tag.contains(&format!("'eva-{id}-laptop'")), "{take_tag}");
    assert!(take_tag.contains("$cm -ceq $tag"), "{take_tag}");
    assert!(!take_tag.contains(&format!("eva-machine:{id}")), "{take_tag}");

    let take_none = win_revoke_script(None, id, None, WIN_KEY_FILE).unwrap();
    assert!(take_none.contains("$key = ''") && take_none.contains("$tag = ''"), "{take_none}");

    let take_bad = win_revoke_script(Some("ssh-ed25519"), id, Some("laptop"), WIN_KEY_FILE).unwrap();
    assert!(take_bad.contains("$key = ''") && take_bad.contains("$tag = ''"), "malformed key must fail closed: {take_bad}");
}

#[test]
fn key_remark_names_this_computer_when_known() {
    let (m, _) = saved(Other { known: true, banner: "OpenSSH_for_Windows_9.5", ..Other::default() });
    let show = m.connect(Request { terminal: true, ..again() }).unwrap();
    let script = crate::tests::decode_encoded(show.line.as_deref().unwrap());
    let id = crate::identifier("mila@gpu-box").unwrap();
    assert!(
        script.contains(&format!("eva-{id}-laptop")),
        "pasted script should name this computer in the key remark: {script}"
    );
}

fn again<'a>() -> Request<'a> {
    Request { address: "mila@gpu-box", again: true, here: "laptop", ..Request::default() }
}

fn saved(other: Other) -> (Machines<FakeHost>, Shared) {
    let (m, other) = setup(other);
    m.save("attic", "mila@gpu-box").unwrap();
    (m, other)
}

#[test]
fn a_sign_in_that_works_already_adds_evas_key_after_one_yes_that_names_both_computers() {
    let (m, other) = saved(Other { known: true, open: true, ..Other::default() });
    let ask = m.connect(again()).unwrap();
    assert_eq!(ask.state, State::AddKey);
    assert!(ask.text.contains("attic") && ask.text.contains("this computer (laptop)"), "{}", ask.text);
    let added = |m: &Machines<FakeHost>| m.host().commands().iter().filter(|c| c.argv.last().unwrap().contains("authorized_keys")).count();
    assert_eq!(added(&m), 0, "nothing is written before the yes");
    assert!(!m.system("mila@gpu-box").unwrap().own_key && m.last_check("mila@gpu-box").unwrap().reachable);

    // The yes. The computer takes the key with the command that adds it.
    other.lock().unwrap().key = true;
    let done = m.connect(Request { yes: Yes::To(ask.stamp.as_deref().unwrap()), ..again() }).unwrap();
    assert_eq!(done.state, State::Connected);
    assert!(m.system("mila@gpu-box").unwrap().own_key);
}

#[test]
fn the_line_names_the_computer_the_program_and_that_a_pin_does_not_work() {
    let (m, other) = saved(Other { known: true, banner: "OpenSSH_for_Windows_9.5", ..Other::default() });
    let show = m.connect(Request { terminal: true, ..again() }).unwrap();
    assert_eq!((show.state, show.on.as_deref(), show.program), (State::Line, Some("attic"), Some("PowerShell as administrator")));
    assert_eq!(show.text, "Go to attic, not this computer (laptop), and do this:");
    assert_eq!(show.steps.len(), 4);
    assert!(show.steps[0].contains("as mila") && show.steps[1].contains("Run as administrator") && show.steps[1].contains("agree when Windows asks"));
    assert!(!show.steps.concat().contains(PIN), "nobody asks for a password here");
    let line = show.line.unwrap();
    assert!(line.starts_with("powershell ") && line.len() < 8000, "{}", line.len());
    let script = crate::tests::decode_encoded(&line);
    assert!(script.contains("'Done. Go back to laptop.'") && script.contains("$env:USERNAME -eq 'mila'"), "{script}");
    let later = show.later.unwrap();
    assert!(later.contains("whoami") && later.contains("behind the backslash") && later.contains("eva machines remove attic"), "{later}");
    let carry = show.carry.unwrap();
    assert!(carry.contains("eva machines add laptop ") && carry.contains("eva machines connect-all"), "{carry}");
    // On the page a password can be typed. It says the same about the PIN.
    let ask = m.connect(again()).unwrap();
    assert!(ask.state == State::SignIn && ask.text.contains(PIN), "{}", ask.text);

    // Eva looks again by herself, with her own key and nothing else, until the line was pasted.
    let before = m.host().commands().len();
    let wait = Request { pasted: true, ..again() };
    assert_eq!(m.connect(wait).unwrap().state, State::Line);
    let signed: Vec<_> = m.host().commands()[before..].iter().filter(|c| c.argv[0] == "ssh" && !c.argv.contains(&"-G".to_owned())).cloned().collect();
    assert!(signed.len() == 1 && signed[0].argv.contains(&"IdentitiesOnly=yes".to_owned()), "{signed:?}");
    other.lock().unwrap().key = true;
    assert_eq!(m.connect(Request { pasted: true, ..again() }).unwrap().state, State::Connected);
}

#[test]
fn a_key_that_is_refused_now_makes_room_for_the_keys_of_the_person() {
    let (m, _) = saved(Other { known: true, open: true, ..Other::default() });
    let id = m.identity("mila@gpu-box").unwrap();
    m.host().write_raw(&id, b"PRIVATE");
    m.host().write_raw(&id.with_extension("pub"), b"ssh-ed25519 AAAAeva eva-1234");
    m.mutate_system("mila@gpu-box", false, |rec| rec.own_key = true).unwrap();
    assert_eq!(m.connect(again()).unwrap().state, State::AddKey);
}

/// The script for Windows, run there against a list of its own.
#[cfg(windows)]
#[test]
fn the_script_for_windows_keeps_every_other_key_and_the_rights_of_the_file() {
    let folder = std::env::temp_dir().join(format!("eva-win-keys-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let list = folder.join("administrators_authorized_keys");
    let copy = folder.join("administrators_authorized_keys.before-eva");
    let id = "0123456789abcdef";
    let key = format!("ssh-ed25519 AAAAeva eva-{id}-laptop");
    let second = format!("ssh-ed25519 AAAAsecond eva-{id}-studio");
    let others = "# my keys\r\nssh-rsa AAAAold caf\u{00e9}@example.com \u{65e5}\u{672c}\u{8a9e}\r\nssh-ed25519 AAAAother it's mine";
    #[track_caller]
    fn powershell(script: &str) -> String {
        let line = crate::identity::win_encoded_command(script);
        // Windows PowerShell must load its own Get-Acl module even when the test runs under PowerShell 7.
        let out = std::process::Command::new("cmd")
            .env_remove("PSModulePath")
            .arg("/c").args(line.split(' ')).output().unwrap();
        assert!(out.status.success(), "PowerShell returned {} for {} characters. {} {}",
            out.status, line.len(), String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }
    let dacl = |path: &Path| {
        powershell(&format!(
            "(Get-Acl -LiteralPath '{}').GetSecurityDescriptorSddlForm('Access')",
            path.display()
        ))
    };
    let place = |admin: &str| format!("$admin = ${admin}; $file = '{}'", list.display());
    let add = crate::identity::win_add_script(&key, &place("true")).unwrap();
    // A matching restricted key must never gain an unrestricted duplicate.
    let restricted = format!(r#"command="echo once only",no-pty  {key}"#);
    std::fs::write(&list, &restricted).unwrap();
    powershell(&add);
    assert_eq!(std::fs::read_to_string(&list).unwrap(), restricted);
    assert!(!copy.exists());
    std::fs::write(&list, others).unwrap();
    // Close the list to Administrators and SYSTEM, like OpenSSH requires.
    powershell(&format!(
        "icacls '{}' /inheritance:r /grant '*S-1-5-32-544:F' /grant '*S-1-5-18:F' | Out-Null",
        list.display()
    ));
    let before = dacl(&list);
    powershell(&add);
    powershell(&add);
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\r\n{key}\r\n"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), others);
    assert_eq!(dacl(&list), before, "the rights of a file that was there stay");
    assert_eq!(dacl(&copy), before, "the copy gets the same rights as the list");

    // A loose copy from an earlier Eva gets closed when Eva next adds or removes a key.
    powershell(&format!("icacls '{}' /inheritance:e /grant '*S-1-5-32-545:R' | Out-Null", copy.display()));
    assert_ne!(dacl(&copy), before);
    powershell(&add);
    assert_eq!(dacl(&copy), before, "add closes a loose copy");

    // With a second Eva key, removing the first keeps the copy (and closes a loose copy).
    powershell(&crate::identity::win_add_script(&second, &place("true")).unwrap());
    powershell(&crate::identity::win_add_script("ssh-ed25519 AAAAsecond eva-other", &place("true")).unwrap());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\r\n{key}\r\n{second}\r\n"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), others);
    powershell(&format!("icacls '{}' /inheritance:e /grant '*S-1-5-32-545:R' | Out-Null", copy.display()));
    powershell(&win_revoke_script(Some(&key), id, Some("laptop"), &place("true")).unwrap());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\r\n{second}\r\n"));
    assert!(copy.exists(), "copy stays while a second Eva key remains");
    assert_eq!(dacl(&copy), before, "revoke closes a loose copy that stays");

    // Wrong-case key data and key text inside comments/options stay untouched, and UTF-8 remarks survive.
    let wrong_case = format!("ssh-ed25519 AAAASECOND eva-{id}-studio");
    let in_comment = format!("ssh-rsa AAAAnote mentions {second}");
    let with_extra = format!("{others}\r\n{wrong_case}\r\n{in_comment}\r\n{second}\r\n");
    std::fs::write(&list, &with_extra).unwrap();
    powershell(&win_revoke_script(Some(&second), id, Some("studio"), &place("true")).unwrap());
    assert_eq!(
        std::fs::read_to_string(&list).unwrap(),
        format!("{others}\r\n{wrong_case}\r\n{in_comment}\r\n")
    );
    assert!(copy.exists(), "wrong-case key still carries Eva remark so backup stays");

    // Removing the last Eva key removes the copy; removing twice is no error and preserves non-ASCII remarks.
    std::fs::write(&list, format!("{others}\r\n{second}\r\n")).unwrap();
    powershell(&win_revoke_script(Some(&second), id, Some("studio"), &place("true")).unwrap());
    assert_eq!(std::fs::read_to_string(&list).unwrap(), format!("{others}\r\n"));
    assert!(!copy.exists(), "copy is gone after removing the last Eva key");
    powershell(&win_revoke_script(Some(&second), id, Some("studio"), &place("true")).unwrap());

    // A list that lost a line from the copy keeps the copy, closed.
    powershell(&add);
    assert!(copy.exists());
    std::fs::write(&list, format!("# my keys\r\nssh-rsa AAAAold caf\u{00e9}@example.com \u{65e5}\u{672c}\u{8a9e}\r\n{key}\r\n")).unwrap();
    powershell(&win_revoke_script(Some(&key), id, Some("laptop"), &place("true")).unwrap());
    assert!(copy.exists(), "copy stays when a line from it is missing in the list");
    assert_eq!(dacl(&copy), before);

    // Removing when the list is gone is no error and leaves the copy alone.
    std::fs::remove_file(&list).unwrap();
    powershell(&win_revoke_script(Some(&key), id, Some("laptop"), &place("true")).unwrap());
    assert!(copy.exists());

    // A new file is closed to everybody but the administrators and the system.
    std::fs::remove_file(&copy).unwrap();
    powershell(&add);
    let new = dacl(&list);
    assert!(new.contains("D:PAI") && new.contains(";;;BA)") && new.contains(";;;SY)") && !new.contains(";;;BU)"), "{new}");
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_saved_computer_that_does_not_answer_says_what_to_look_at_and_is_noted() {
    let m = Machines::new("/fake-data", FakeHost::new());
    let host = "mila@gpu-box";
    m.save("attic", host).unwrap();
    for (said, state, part) in [
        ("ssh: connect to host gpu-box port 22: Operation timed out", State::NoAnswer, "firewall"),
        ("ssh: connect to host gpu-box port 22: Connection refused", State::SshOff, "Optional features and add OpenSSH Server"),
    ] {
        m.host().on_run(move |argv| match argv.iter().any(|a| a == "-G") {
            true => out(0, "user mila\nhostname gpu-box\nport 22\n", ""),
            false => out(255, "", said),
        }, |_, _| {});
        let no = m.connect(again()).unwrap();
        assert_eq!(no.state, state, "{}", no.text);
        // Nobody knows its system yet, so there is a step for each one. Windows has no server at first.
        for part in [part, "systemctl enable --now sshd", "Remote Login", "Start-Service sshd"] {
            assert!(no.steps.concat().contains(part), "{part}: {:?}", no.steps);
        }
        assert!(!m.last_check(host).unwrap().reachable, "eva machines shows it");
        assert!(m.repair(host).is_some());
    }
}

#[test]
fn the_yes_to_a_key_is_kept_when_the_password_was_wrong() {
    let (m, other) = saved(Other::default());
    let first = m.connect(again()).unwrap();
    assert_eq!(first.state, State::NewKey);
    assert_eq!(m.connect(Request { yes: Yes::Before, ..again() }).unwrap().state, State::NewKey, "only the person says yes to a key");
    run(&m, &other, &[QUESTION], 255, "mila@gpu-box: Permission denied (publickey,password).", false);
    let wrong = m.connect(Request { confirmed: Some(PRINT), password: Some(Secret::new(PASSWORD.into())), helper: Some(Path::new(HELPER)), ..again() }).unwrap();
    assert_eq!(wrong.state, State::WrongPassword, "{}", wrong.text);
    // Later the password is asked for, and the key is not compared again.
    assert_eq!(m.connect(again()).unwrap().state, State::SignIn);
}

#[test]
fn a_key_that_was_kept_is_never_written_over_with_another_one() {
    let (m, _) = saved(Other::default());
    let kept = m.identity("mila@gpu-box").unwrap().with_file_name(KNOWN_HOSTS);
    m.host().write_raw(&kept, b"gpu-box ssh-ed25519 AAAAfirst\n");
    let there = There { target: "mila@gpu-box".into(), port: None, suggested: String::new(), label: Some("attic".into()), saved: true, here: "laptop".into() };
    let fresh = kept.with_file_name("known_hosts.new");
    // ssh calls a key of another kind new, and not changed.
    for second in ["gpu-box ssh-ed25519 AAAAsecond\n", "gpu-box ssh-rsa AAAAsecond\n", "GPU-box ssh-ed25519 AAAAsecond\n"] {
        m.host().write_raw(&fresh, second.as_bytes());
        assert!(m.keep(&there, &fresh).unwrap_err().message().contains("another key"), "{second}");
        assert_eq!(m.host().read_file(&kept).unwrap(), b"gpu-box ssh-ed25519 AAAAfirst\n");
    }
}

#[test]
fn one_walk_to_a_windows_computer_is_enough_for_its_key_and_the_line() {
    let (m, _) = saved(Other { banner: "OpenSSH_for_Windows_9.5", ..Other::default() });
    let ask = m.connect(again()).unwrap();
    assert_eq!((ask.state, ask.program, ask.on.as_deref()), (State::NewKey, Some("PowerShell as administrator"), Some("attic")));
    let script = crate::tests::decode_encoded(ask.line.as_deref().unwrap());
    assert!(script.contains("ssh_host_ed25519_key.pub") && script.contains("AAAAeva"), "{script}");
    assert!(ask.steps.len() == 4 && ask.steps[3].contains("shows the key of attic"), "{:?}", ask.steps);
    // The line adds the key before the yes, so nothing else is promised here.
    assert!(!ask.text.contains("After your yes"), "{}", ask.text);
    // The yes is kept while Eva waits for the line, so nobody compares the key a second time.
    let waits = |confirmed| m.connect(Request { pasted: true, confirmed, ..again() }).unwrap().state;
    assert_eq!((waits(Some(PRINT)), waits(None)), (State::Line, State::Line));
    // With a password it is one step at home, so nothing is pasted.
    let (m, _) = saved(Other::default());
    assert!(m.connect(again()).unwrap().line.is_none());
}

#[test]
fn a_changed_key_on_the_way_never_costs_the_computer_behind_it() {
    let (m, _) = saved(Other::default());
    let there = There { target: "mila@gpu-box".into(), port: None, suggested: String::new(), label: Some("attic".into()), saved: true, here: "laptop".into() };
    let said = format!("debug1: Executing proxy command: exec ssh -W gpu-box jump\nConnection closed by UNKNOWN port 65535\n{}\n{CHANGED}", crate::cause::OTHERS);
    let stop = m.told(&there, Cause::ChangedKey, &said);
    assert!(stop.state == State::ChangedKey && stop.command.is_none() && stop.text.contains("on the way to attic"), "{}", stop.text);
    assert!(m.told(&there, Cause::ChangedKey, CHANGED).command.is_some());
}

#[test]
fn every_look_at_a_key_has_a_file_of_its_own() {
    let folder = Path::new("/fake-data/ssh/x");
    let (one, two) = (new_list(folder), new_list(folder));
    assert!(one != two && one.parent() == Some(folder) && one.to_string_lossy().ends_with(NEW_LIST));
}

//! The password on its way: from Eva through its own program to OpenSSH, and to nothing else.
#![cfg(unix)]

use eva_machines::signin::{Request, State};
use eva_machines::{MachineHost, Machines, Secret, SystemHost};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

const PASSWORD: &str = "correct 'horse' \"battery\" $HOME \\ ü";
const EVA_D: &str = env!("CARGO_BIN_EXE_eva-d");

/// Speaks like ssh to a computer that takes a password once and then knows Eva's key. It writes
/// down every argument and its whole environment.
const SSH: &str = r#"#!/bin/sh
here=${0%/*}
{ echo "== $*"; env; } >> "$here/seen"
case " $* " in
  *" -V "*) echo "OpenSSH_9.9p1, a test" >&2; exit 0;;
  *" -G "*) printf 'user mila\nhostname gpu-box\nport 2222\n'; exit 0;;
  *accept-new*)
    file=$(printf '%s\n' "$@" | sed -n 's/^UserKnownHostsFile="\(.*\)"$/\1/p')
    printf '[gpu-box]:2222 %s\n' "$(cut -d' ' -f1,2 "$here/host.pub")" > "$file"
    echo "mila@gpu-box: Permission denied (publickey,password)." >&2; exit 255;;
  *PubkeyAuthentication=no*)
    # A strange question first, when the test wants one.
    if [ -f "$here/strange" ]; then
      "$SSH_ASKPASS" "Enter passphrase for key '/home/user/.ssh/id_ed25519': " > "$here/strange-got"
      echo "$?" >> "$here/strange-got"
      sleep 5
    fi
    "$SSH_ASKPASS" "mila@gpu-box's password: " > "$here/got" || exit 255
    # It was wrong: ssh asks again in the other way.
    if [ -f "$here/wrong" ]; then
      "$SSH_ASKPASS" "(mila@gpu-box) Password: " > "$here/again"
      sleep 5; exit 255
    fi
    touch "$here/paired"; exit 0;;
esac
case "$*" in *known_hosts*) ;; *)
  echo "No ED25519 host key is known for [gpu-box]:2222 and you have requested strict checking." >&2
  echo "Host key verification failed." >&2; exit 255;; esac
if [ -f "$here/paired" ]; then
  echo "debug1: Server accepts key: x/workbench_ed25519 ED25519 SHA256:x explicit" >&2
  echo '{"system":"Linux","hostname":"gpu-room"}'; exit 0
fi
echo "mila@gpu-box: Permission denied (publickey,password)." >&2; exit 255
"#;

fn ask(home: &Path, confirmed: Option<&str>, password: bool) -> eva_machines::signin::Outcome {
    Machines::new(home, SystemHost::new()).connect(Request {
        address: "mila@gpu-box:2222",
        confirmed,
        password: password.then(|| Secret::new(PASSWORD.into())),
        helper: Some(Path::new(EVA_D)),
        ..Request::default()
    }).unwrap()
}

// One test, because it changes PATH for this whole program.
#[test]
fn the_password_reaches_openssh_once_and_nothing_else() {
    let temp = tempfile::tempdir().unwrap();
    let bin = temp.path().join("bin");
    let home = temp.path().join("eva home");
    std::fs::create_dir_all(&bin).unwrap();
    let keygen = |args: &[&str]| {
        assert!(std::process::Command::new("ssh-keygen").args(args).status().unwrap().success());
    };
    let host = bin.join("host");
    keygen(&["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", host.to_str().unwrap()]);
    std::fs::write(bin.join("ssh"), SSH).unwrap();
    std::fs::set_permissions(bin.join("ssh"), std::fs::Permissions::from_mode(0o700)).unwrap();

    // A real program of OpenSSH asks the real eva-d, which asks here. It gets the answer.
    let locked = temp.path().join("locked");
    keygen(&["-q", "-t", "ed25519", "-N", PASSWORD, "-f", locked.to_str().unwrap()]);
    let open = ["ssh-keygen", "-y", "-f", locked.to_str().unwrap()].map(String::from);
    let mut asked = Vec::new();
    let out = SystemHost::new().run_asking(&open, Path::new(EVA_D), Duration::from_secs(20), &mut |prompt| {
        asked.push(prompt.to_owned());
        Some(Secret::new(PASSWORD.into()))
    }).unwrap();
    assert_eq!(out.exit_code, 0, "{}", String::from_utf8_lossy(&out.stderr));
    assert!(asked.len() == 1 && asked[0].starts_with("Enter passphrase"), "{asked:?}");
    // Without an answer it is stopped at once.
    let begun = std::time::Instant::now();
    let out = SystemHost::new().run_asking(&open, Path::new(EVA_D), Duration::from_secs(20), &mut |_| None).unwrap();
    assert!(out.exit_code != 0 && begun.elapsed() < Duration::from_secs(10));

    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    std::env::set_var("PATH", path);
    std::env::set_var("EVA_API_TOKEN", "never-for-ssh");

    let first = ask(&home, None, true);
    assert_eq!(first.state, State::NewKey);
    let print = first.fingerprint.unwrap();
    assert_eq!(ask(&home, Some(&print), false).state, State::SignIn);
    assert!(!bin.join("got").exists());
    assert!(std::fs::read_dir(home.join("ssh")).unwrap().next().is_none(), "an attempt that is not finished leaves nothing");

    // A passphrase question is refused, and the password is not given out after it either.
    std::fs::write(bin.join("strange"), "").unwrap();
    let begun = std::time::Instant::now();
    assert_eq!(ask(&home, Some(&print), true).state, State::Line);
    assert!(begun.elapsed() < Duration::from_secs(5), "ssh is stopped, not waited for");
    assert!(!bin.join("got").exists());
    std::fs::remove_file(bin.join("strange")).unwrap();

    // A wrong one is not sent a second time.
    std::fs::write(bin.join("wrong"), "").unwrap();
    assert_eq!(ask(&home, Some(&print), true).state, State::WrongPassword);
    assert_eq!(std::fs::read_to_string(bin.join("again")).unwrap(), "");
    std::fs::remove_file(bin.join("wrong")).unwrap();

    let done = ask(&home, Some(&print), true);
    assert_eq!(done.state, State::Connected, "{}", done.text);
    assert_eq!(std::fs::read_to_string(bin.join("got")).unwrap(), format!("{PASSWORD}\n"));

    // Neither an argument, the environment nor a file of Eva has it.
    let seen = std::fs::read_to_string(bin.join("seen")).unwrap();
    assert!(seen.contains("SSH_ASKPASS_REQUIRE=force") && seen.contains("EVA_SSH_QUESTION="));
    assert!(!seen.contains("horse"));
    let runs: Vec<_> = seen.split("== ").filter(|run| run.contains("SSH_ASKPASS_REQUIRE=force")).collect();
    assert_eq!(runs.len(), 3);
    assert!(runs.iter().all(|run| !run.contains("never-for-ssh")));
    let mut folders = vec![home];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()) {
            if entry.is_dir() {
                folders.push(entry);
            } else {
                assert!(!String::from_utf8_lossy(&std::fs::read(&entry).unwrap()).contains("horse"), "{entry:?}");
            }
        }
    }
    // Its socket is gone.
    let socket = seen.lines().find_map(|l| l.strip_prefix("EVA_SSH_QUESTION=")).unwrap();
    assert!(!Path::new(socket).parent().unwrap().exists());
}

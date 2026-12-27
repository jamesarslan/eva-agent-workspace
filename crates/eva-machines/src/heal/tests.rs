use super::*;
use crate::signin::introduce::tests::{public_key, Computer, Eva, Net};
use crate::signin::{Request, State, Yes};

const HOST: &str = "mila@192.0.2.10";

/// A laptop that has checked `gpu-box` once.
fn two() -> (Net, Eva) {
    let net = Net::default();
    let laptop = net.add("laptop", "192.0.2.5", false, true).unwrap();
    net.add("gpu-box", "192.0.2.10", false, true);
    net.knows("laptop", "gpu-box", &laptop);
    laptop.check(HOST).unwrap();
    (net, laptop)
}

fn runs(eva: &Eva) -> usize {
    eva.host().commands().len()
}

#[test]
fn ssh_says_where_it_went_and_which_key_it_checked() {
    let said = "debug1: Connecting to gpu-box.local [192.0.2.10] port 2222.\ndebug1: Server host key: ssh-ed25519 SHA256:abc\ndebug1: Host '[gpu-box.local]:2222' is known and matches the ED25519 host key.\n";
    let seen_there = seen(said).unwrap();
    assert_eq!(seen_there, Seen { address: Some("192.0.2.10".into()), port: Some(2222), known_as: "[gpu-box.local]:2222".into(), key: "SHA256:abc".into() });
    // Through another computer the address belongs to that one.
    let proxy = format!("debug1: Executing proxy command: exec ssh -W x jump\n{said}");
    assert_eq!(seen(&format!("{proxy}\n{}\n", crate::cause::OTHERS)).unwrap().address, None);
    assert_eq!(seen(&proxy), None, "that computer could have written this");
    assert_eq!(seen(&format!("debug1: SSH2_MSG_NEWKEYS received\n{said}")), None);
    assert_eq!(seen("debug1: Connecting to gpu-box [192.0.2.10] port 22."), None, "no key was checked");
    assert!(slow("gpu-box.local") && slow("[gpu-box.LOCAL]:2222") && !slow("gpu-box") && !slow("local.example.com"));
    let known = Settings::read("user mila\nhostname gpu-box\nport 2222\nproxyjump none\n");
    assert!(known.known_as == "[gpu-box]:2222" && !known.on_the_way);
    assert!(Settings::read("hostname x\nproxyjump jump-box\n").on_the_way);
}

#[test]
fn a_new_address_is_found_under_the_name_and_kept() {
    let (net, laptop) = two();
    assert_eq!(laptop.system(HOST).unwrap().place.unwrap().hostname.as_deref(), Some("gpu-box"));
    net.change("gpu-box", |c| c.address = "192.0.2.77");
    laptop.check(HOST).unwrap();
    assert_eq!(laptop.now_at(HOST).as_deref(), Some("192.0.2.77"));
    // From now on every command goes there at once, still held against the same key.
    let args = laptop.batch_ssh_argv(HOST).unwrap().join(" ");
    assert!(args.starts_with("ssh -o ConnectTimeout=4 -o HostName=192.0.2.77 -o HostKeyAlias=192.0.2.10 "), "{args}");
    let before = runs(&laptop);
    laptop.check(HOST).unwrap();
    assert_eq!(runs(&laptop) - before, 2, "no more looking");

    // It moves again: the found address leads nowhere now.
    net.change("gpu-box", |c| c.address = "192.0.2.78");
    laptop.check(HOST).unwrap();
    assert_eq!(laptop.now_at(HOST).as_deref(), Some("192.0.2.78"));
}

#[test]
fn another_computer_at_the_old_address_is_never_taken_for_it() {
    let (net, laptop) = two();
    net.change("gpu-box", |c| c.address = "192.0.2.77");
    net.add("printer", "192.0.2.10", false, false);
    laptop.check(HOST).unwrap();
    assert_eq!(laptop.now_at(HOST).as_deref(), Some("192.0.2.77"), "found under its name, with its own key");

    // Away, and the newer address belongs to somebody else too: it is away, not changed.
    net.change("gpu-box", |c| c.address = "192.0.2.99");
    net.0.lock().unwrap().remove("printer");
    net.add("camera", "192.0.2.77", false, false);
    let gone = net.0.lock().unwrap().remove("gpu-box");
    assert_eq!(laptop.check(HOST).unwrap_err().cause(), Some(Cause::NoAnswer));
    assert_eq!(laptop.now_at(HOST), None);
    // So does a stranger at the address that was saved first, because it has moved since.
    net.add("printer", "192.0.2.10", false, false);
    assert_eq!(laptop.check(HOST).unwrap_err().cause(), Some(Cause::NoAnswer));
    assert!(!laptop.repair(HOST).unwrap().yours);
    // Another key under its own name is another matter.
    let gone = gone.unwrap();
    net.0.lock().unwrap().insert("gpu-box", Computer { key: public_key("installed again"), ..gone });
    assert_eq!(laptop.check(HOST).unwrap_err().cause(), Some(Cause::ChangedKey));
}

#[test]
fn a_computer_that_moved_and_has_another_key_now_waits_for_the_person() {
    let (net, laptop) = two();
    net.change("gpu-box", |c| c.address = "192.0.2.77");
    laptop.check(HOST).unwrap();
    // Nobody is at the address that was saved, and the computer shows another key at the new one.
    net.change("gpu-box", |c| c.key = public_key("installed again"));
    assert_eq!(laptop.check(HOST).unwrap_err().cause(), Some(Cause::ChangedKey));
    assert!(laptop.repair(HOST).unwrap().yours && laptop.due().is_empty());
    // A second look says the same, and so does signing in again, with one command that helps.
    assert_eq!(laptop.check(HOST).unwrap_err().cause(), Some(Cause::ChangedKey));
    let again = |address: &'static str| Request { address, again: true, here: "laptop", yes: Yes::Before, terminal: true, ..Request::default() };
    let stop = laptop.connect(again(HOST)).unwrap();
    assert_eq!(stop.state, State::ChangedKey, "{}", stop.text);
    assert_eq!(stop.command.as_deref(), Some("eva machines remove gpu-box --yes\neva machines add gpu-box mila@192.0.2.77\neva machines pair gpu-box"));
    assert!(net.0.lock().unwrap()["gpu-box"].lets_in.is_empty());
    laptop.remove(HOST).unwrap();
    laptop.save("gpu-box", "mila@192.0.2.77").unwrap();
    let ask = laptop.connect(again("mila@192.0.2.77")).unwrap();
    assert_eq!((ask.state, ask.fingerprint), (State::NewKey, crate::signin::introduce::fingerprint(&public_key("installed again"))));
}

#[test]
fn a_changed_key_stops_and_waits_for_the_person() {
    let (net, laptop) = two();
    net.change("gpu-box", |c| c.key = public_key("installed again"));
    assert_eq!(laptop.check(HOST).unwrap_err().cause(), Some(Cause::ChangedKey));
    let repair = laptop.repair(HOST).unwrap();
    assert!(repair.yours && repair.text.starts_with("gpu-box shows another key than before."), "{repair:?}");
    assert_eq!(repair.command.as_deref(), Some("eva machines pair gpu-box"));
    assert!(laptop.due().is_empty(), "Eva does not try it again by herself");
    assert_eq!(laptop.now_at(HOST), None);
}

#[test]
fn eva_looks_again_by_herself_with_growing_pauses() {
    let (net, laptop) = two();
    net.change("gpu-box", |c| c.ssh = false);
    laptop.check(HOST).unwrap_err();
    assert!(laptop.due().is_empty(), "not at once");
    assert!(laptop.repair(HOST).unwrap().text.contains("sudo systemctl enable --now sshd"));
    let mut pauses = Vec::new();
    let mut waits = Waits::default();
    for _ in 0..9 {
        waits = waits.after(1000);
        pauses.push(waits.next - 1000);
    }
    assert_eq!(pauses, [60, 120, 240, 480, 960, 1920, 3600, 3600, 3600]);
    laptop.mutate_system(HOST, false, |rec| rec.waits = Some(Waits { tries: 3, next: 0 })).unwrap();
    assert_eq!(laptop.due(), [HOST]);
    net.change("gpu-box", |c| c.ssh = true);
    laptop.check(HOST).unwrap();
    assert!(laptop.due().is_empty() && laptop.system(HOST).unwrap().waits.is_none() && laptop.repair(HOST).is_none());
}

#[test]
fn a_name_that_is_slow_to_find_is_used_only_when_the_address_fails() {
    let net = Net::default();
    let laptop = net.add("laptop", "192.0.2.5", false, true).unwrap();
    net.add("gpu-box", "192.0.2.10", false, false);
    net.change("gpu-box", |c| c.friends.push("laptop"));
    let host = "mila@gpu-box.local";
    laptop.save("gpu-box", host).unwrap();
    let list = laptop.identity(host).unwrap().with_file_name("known_hosts");
    laptop.host().write_raw(&list, format!("gpu-box.local {}\n", public_key("gpu-box")).as_bytes());
    laptop.check(host).unwrap();
    assert!(laptop.batch_ssh_argv(host).unwrap().join(" ").contains("HostName=192.0.2.10 -o HostKeyAlias=gpu-box.local"));
    net.change("gpu-box", |c| c.address = "192.0.2.11");
    laptop.check(host).unwrap();
    assert!(laptop.batch_ssh_argv(host).unwrap().join(" ").contains("HostName=192.0.2.11 "));
}

#[test]
fn the_doctor_says_what_is_wrong_and_what_to_do_without_asking_a_computer() {
    let net = Net::default();
    let laptop = net.add("laptop", "192.0.2.5", false, true).unwrap();
    assert_eq!(laptop.doctor_row().status, Status::Skip);
    laptop.save("gpu-box", HOST).unwrap();
    // Nobody has signed in yet. That is no computer without a problem.
    let row = laptop.doctor_row();
    assert_eq!((row.status, row.fix.as_str()), (Status::Warn, "Run: eva machines pair gpu-box"), "{row:?}");
    let missed = |cause| laptop.mutate_system(HOST, true, |rec| rec.last_check = Some(LastCheck {
        reachable: false, kex_algorithm: None, pq_kex: false, error: Some("It failed.".into()), cause, checked: 1,
    })).unwrap();
    // It is only away: nothing for the person to do.
    missed(Some(Cause::NoAnswer));
    let row = laptop.doctor_row();
    assert!(row.status == Status::Ok && row.detail.contains("gpu-box does not answer"), "{row:?}");
    for (cause, fix) in [
        (Some(Cause::SignIn), "Run: eva machines pair gpu-box"),
        (Some(Cause::ChangedKey), "Run: eva machines pair gpu-box"),
        (Some(Cause::SshOff), "Then run: eva machines check gpu-box"),
        (None, "Run: eva machines check gpu-box"),
    ] {
        missed(cause);
        let row = laptop.doctor_row();
        assert_eq!((row.status, row.fix.as_str()), (Status::Warn, fix), "{row:?}");
        assert!(row.detail.contains("gpu-box"), "{row:?}");
    }
}

#[test]
fn a_blank_in_the_home_folder_does_not_split_the_lists_of_ssh() {
    let settings = |line: &str| Settings::read(&format!("user mila\nhostname gpu-box\nport 22\nuserknownhostsfile {line}\n")).lists;
    assert_eq!(settings("C:\\Users\\Mila Example/.ssh/known_hosts C:\\Users\\Mila Example/.ssh/known_hosts2"),
        ["C:\\Users\\Mila Example/.ssh/known_hosts", "C:\\Users\\Mila Example/.ssh/known_hosts2"]);
    assert_eq!(settings("/home/mila/.ssh/known_hosts /home/mila/.ssh/known_hosts2"), ["/home/mila/.ssh/known_hosts", "/home/mila/.ssh/known_hosts2"]);
}

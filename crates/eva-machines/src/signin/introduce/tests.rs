//! A small network of computers. Each one runs the real code on its own [`FakeHost`]; between them
//! stands a stand-in for ssh and sshd that knows host keys, lists of keys and addresses.
use super::*;
use crate::host::{CommandError, CommandOutput};
use crate::signin::Request;
use crate::tests::FakeHost;
use crate::{RemoteOs, POSIX_CHECK_CMD, WIN_DETECT, WIN_POWERSHELL};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The list of host keys of the person.
pub(crate) const PERSONS: &str = "/home/mila/.ssh/known_hosts";

pub(crate) type Eva = Arc<Machines<FakeHost>>;

/// One computer as the others see it.
#[derive(Clone)]
pub(crate) struct Computer {
    pub address: &'static str,
    pub key: String,
    pub ssh: bool,
    pub windows: bool,
    /// The keys that may sign in.
    pub lets_in: Vec<String>,
    /// Computers whose person can sign in with keys of their own.
    pub friends: Vec<&'static str>,
    /// What it prints while somebody signs in. That can look like words of ssh.
    pub banner: String,
    /// What it calls itself.
    pub calls_itself: String,
    pub eva: Option<Eva>,
}

#[derive(Clone, Default)]
pub(crate) struct Net(pub Arc<Mutex<HashMap<&'static str, Computer>>>);

/// A real public key line, so that its fingerprint can be read.
pub(crate) fn public_key(seed: &str) -> String {
    let mut blob = vec![0, 0, 0, 11];
    blob.extend(b"ssh-ed25519");
    blob.extend([0, 0, 0, 32]);
    blob.extend(digest(&SHA256, seed.as_bytes()).as_ref());
    format!("ssh-ed25519 {}", B64.encode(blob))
}

fn out(code: i32, stdout: impl Into<String>, stderr: String) -> Result<CommandOutput, CommandError> {
    Ok(CommandOutput { exit_code: code, stdout: stdout.into().into_bytes(), stderr: stderr.into_bytes() })
}

impl Net {
    /// Put a computer there. `None`: it has no Eva.
    pub fn add(&self, name: &'static str, address: &'static str, windows: bool, with_eva: bool) -> Option<Eva> {
        let eva = with_eva.then(|| {
            let eva = Arc::new(Machines::new(format!("/data/{name}"), FakeHost::new()));
            let files = Arc::new(Mutex::new(HashMap::new()));
            let (net, seen, shown) = (self.clone(), files.clone(), self.clone());
            eva.host().on_run(move |argv| net.run(name, argv, &seen.lock().unwrap()), move |argv, now| {
                if argv[0] == "ssh-keygen" && argv[1] == "-q" {
                    let key = PathBuf::from(argv.last().unwrap());
                    let line = format!("{} eva-1234", public_key(argv.last().unwrap()));
                    now.insert(key.with_extension("pub"), line.into_bytes());
                    now.insert(key, b"PRIVATE".to_vec());
                }
                // ssh keeps the key that it was shown.
                if argv.iter().any(|a| a == "StrictHostKeyChecking=accept-new") {
                    let file = argv.iter().find_map(|a| a.strip_prefix("UserKnownHostsFile=")).unwrap();
                    let address = host_part(&argv[argv.len() - 2]);
                    if let Some(there) = shown.0.lock().unwrap().values().find(|c| c.address == address) {
                        now.insert(file.trim_matches('"').into(), format!("{address} {}\n", there.key).into_bytes());
                    }
                }
                *files.lock().unwrap() = now.clone();
            });
            eva
        });
        self.0.lock().unwrap().insert(name, Computer {
            address, key: public_key(name), ssh: true, windows, lets_in: Vec::new(), friends: Vec::new(),
            banner: String::new(), calls_itself: name.to_uppercase(), eva: eva.clone(),
        });
        eva
    }

    pub fn change(&self, name: &str, change: impl FnOnce(&mut Computer)) {
        change(self.0.lock().unwrap().get_mut(name).unwrap());
    }

    fn get(&self, name: &str) -> Computer {
        self.0.lock().unwrap()[name].clone()
    }

    fn card(&self, name: &'static str) -> String {
        format!("Welcome\neva-card\nmila\n{}\nssh-rsa AAAAB3 old\n{} root@{name}\n", self.get(name).calls_itself, self.get(name).key)
    }

    fn let_in(&self, name: &str, line: &str) {
        // The whole line stands in quotes, and the key alone as well.
        let key = line.split(['\'', '"']).filter(|part| part.starts_with("ssh-ed25519 ")).max_by_key(|part| part.len()).unwrap().to_owned();
        self.change(name, |c| if !c.lets_in.contains(&key) { c.lets_in.push(key) });
    }

    /// A program on `from`. The words of `ssh -v` come apart from those of the other computer.
    fn run(&self, from: &'static str, argv: &[String], files: &HashMap<PathBuf, Vec<u8>>) -> Result<CommandOutput, CommandError> {
        let mut done = self.run_there(from, argv, files)?;
        if argv.iter().any(|a| a == "-v") {
            let said = text(&done.stderr);
            let banner = self.0.lock().unwrap().values().find(|c| said.contains(&format!(" [{}] port", c.address)))
                .map(|c| c.banner.clone()).unwrap_or_default();
            done.stderr = format!("{said}\n{}\n{banner}", crate::cause::OTHERS).into_bytes();
        }
        Ok(done)
    }

    fn run_there(&self, from: &'static str, argv: &[String], files: &HashMap<PathBuf, Vec<u8>>) -> Result<CommandOutput, CommandError> {
        let last = argv.last().unwrap().clone();
        match argv[0].as_str() {
            "ssh-keygen" if argv[1] == "-lf" => {
                let line = String::from_utf8(files[&PathBuf::from(&last)].clone()).unwrap();
                let key = line.split_once(' ').unwrap().1.trim();
                return out(0, format!("256 {} x (ED25519)\n", fingerprint(key).unwrap()), String::new());
            }
            "ssh-keygen" if argv[1] == "-F" => {
                let line = String::from_utf8_lossy(&files[&PathBuf::from(&last)]).into_owned();
                let found: String = line.lines().filter(|l| l.starts_with(&format!("{} ", argv[2]))).map(|l| format!("# Host {} found: line 1\n{l}\n", argv[2])).collect();
                return out(i32::from(found.is_empty()), found, String::new());
            }
            "ssh-keygen" => return out(0, "", String::new()),
            "sh" if last == POSIX_CARD => return out(0, self.card(from), String::new()),
            "sh" => {
                self.let_in(from, &last);
                return out(0, "", String::new());
            }
            // What this computer does to itself when it runs Windows.
            "powershell" => {
                let script = crate::tests::decode_encoded(&argv.join(" "));
                if script.contains(CARD) {
                    return out(0, self.card(from), String::new());
                }
                self.let_in(from, &script);
                return out(0, "", String::new());
            }
            "ssh" => {}
            other => panic!("{other}"),
        }
        let set = |key: &str| argv.iter().find_map(|a| a.strip_prefix(key)?.strip_prefix('=')).map(str::to_owned);
        if last == "-V" {
            return out(0, "", "OpenSSH_10.0p2".into());
        }
        let host = if argv.iter().any(|a| a == "-G") { &last } else { &argv[argv.len() - 2] };
        let asked = set("HostName").unwrap_or_else(|| host_part(host).to_owned());
        let alias = set("HostKeyAlias").unwrap_or_else(|| asked.clone());
        if argv.iter().any(|a| a == "-G") {
            return out(0, format!("user mila\nhostname {asked}\nport 22\nuserknownhostsfile {PERSONS}\n{}", set("HostKeyAlias").map(|a| format!("hostkeyalias {a}\n")).unwrap_or_default()), String::new());
        }
        let there = self.0.lock().unwrap().iter()
            .find(|(name, c)| c.address == asked || asked == format!("{name}.local")).map(|(n, c)| (*n, c.clone()));
        let Some((name, there)) = there else {
            let missed = if asked.starts_with("192.") { format!("ssh: connect to host {asked} port 22: Operation timed out") }
                else { format!("ssh: Could not resolve hostname {asked}: not known") };
            return out(255, "", missed);
        };
        if !there.ssh {
            return out(255, "", format!("ssh: connect to host {asked} port 22: Connection refused"));
        }
        let print = fingerprint(&there.key).unwrap();
        let mut said = format!("debug1: Connecting to {asked} [{}] port 22.\ndebug1: Remote protocol version 2.0, remote software version OpenSSH{}_9.5\ndebug1: Server host key: ssh-ed25519 {print}\n",
            there.address, if there.windows { "_for_Windows" } else { "" });
        let lists: String = files.iter().filter(|(p, _)| argv.iter().any(|a| a.contains("KnownHostsFile=") && a.contains(&p.to_string_lossy().replace('\\', "/"))))
            .map(|(_, b)| String::from_utf8_lossy(b).into_owned()).collect();
        let known: Vec<&str> = lists.lines().filter_map(|l| l.strip_prefix(&format!("{alias} "))).collect();
        if known.contains(&there.key.as_str()) || set("StrictHostKeyChecking").as_deref() == Some("accept-new") {
            said += &format!("debug1: Host '{alias}' is known and matches the ED25519 host key.\n");
        } else if known.is_empty() {
            return out(255, "", format!("{said}No ED25519 host key is known for {alias} and you have requested strict checking.\nHost key verification failed."));
        } else {
            return out(255, "", format!("{said}@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key verification failed."));
        }
        said += "debug1: SSH2_MSG_NEWKEYS received\n";
        let own = argv.iter().position(|a| a == "-i").map(|i| PathBuf::from(&argv[i + 1])).and_then(|key| {
            let line = String::from_utf8(files.get(&key.with_extension("pub"))?.clone()).unwrap();
            // sshd looks at the key, and not at the remark behind it.
            let key_of = |line: &str| line.split_whitespace().nth(1).map(str::to_owned);
            there.lets_in.iter().any(|l| key_of(l) == key_of(&line)).then_some(key)
        });
        // With one key named, ssh leaves the usual ones of the person out.
        let friend = there.friends.contains(&from) && !argv.iter().any(|a| a == "-i");
        let signed = match own {
            _ if set("PreferredAuthentications").as_deref() == Some("none") => None,
            Some(key) => Some(key.to_string_lossy().into_owned()),
            None => friend.then(|| "/home/mila/.ssh/id_ed25519".to_owned()),
        };
        let Some(signed) = signed else {
            return out(255, "", format!("{said}mila@{asked}: Permission denied (publickey,password)."));
        };
        said += &format!("debug1: Server accepts key: {signed} ED25519 SHA256:x\n");
        if last == WIN_DETECT {
            return out(0, if there.windows { "Windows_NT\r\n" } else { "%OS% :OS\n" }, said);
        }
        if last == "exit" {
            return out(0, "", said);
        }
        if last == WIN_POWERSHELL || last == POSIX_CHECK_CMD {
            return out(0, format!(r#"{{"system":"Demo OS","hostname":"{name}"}}"#), said);
        }
        if last.contains(COMMAND) {
            let Some(eva) = there.eva else { return out(127, "", "sh: eva: not found".into()) };
            // The fake keeps what arrived on standard input beside the command.
            let asks = self.get(from).eva.unwrap().host().last_stdin().unwrap();
            let body: Value = serde_json::from_slice(&asks).unwrap();
            assert_eq!(body["do"], DO);
            let answer = match eva.introduced(&serde_json::from_value(body["ask"].clone()).unwrap()) {
                Ok(answer) => json!({"ok": true, "answer": answer, "you": self.get(from).address}),
                Err(no) => json!({"no": no}),
            };
            return out(0, answer.to_string(), said);
        }
        if last.starts_with("powershell ") {
            let script = crate::tests::decode_encoded(&last);
            if script.contains(CARD) {
                return out(0, self.card(name), said);
            }
            self.let_in(name, &script);
            return out(0, "", said);
        }
        if last == POSIX_CARD {
            return out(0, self.card(name), said);
        }
        if last.contains("authorized_keys") {
            self.let_in(name, &last);
            return out(0, "", said);
        }
        panic!("{from} ran {argv:?}");
    }

    /// The person on `from` has signed in to `to` before and compared its key.
    pub fn knows(&self, from: &'static str, to: &'static str, eva: &Eva) -> String {
        let host = format!("mila@{}", self.get(to).address);
        self.change(to, |c| c.friends.push(from));
        eva.save(to, &host).unwrap();
        let list = eva.identity(&host).unwrap().with_file_name("known_hosts");
        eva.host().write_raw(&list, format!("{} {}\n", self.get(to).address, self.get(to).key).as_bytes());
        host
    }
}

fn three() -> (Net, Eva, Eva, Eva) {
    let net = Net::default();
    let laptop = net.add("laptop", "192.0.2.5", false, true).unwrap();
    let gpu = net.add("gpu-box", "192.0.2.10", false, true).unwrap();
    let windows = net.add("windows-box", "192.0.2.20", true, true).unwrap();
    net.knows("laptop", "gpu-box", &laptop);
    net.knows("laptop", "windows-box", &laptop);
    (net, laptop, gpu, windows)
}

fn ways(plan: &Plan) -> Vec<String> {
    plan.links.iter().map(|l| format!("{} > {}: {:?}", l.from, l.to, l.way)).collect()
}

#[test]
fn one_yes_connects_three_computers_in_every_direction() {
    let (net, laptop, gpu, windows) = three();
    let mut plan = laptop.together("laptop");
    assert_eq!(ways(&plan), [
        "laptop > gpu-box: Works", "laptop > windows-box: Works",
        "gpu-box > laptop: Missing", "gpu-box > windows-box: Missing",
        "windows-box > laptop: Missing", "windows-box > gpu-box: Missing",
    ]);
    assert!(gpu.labels().is_empty() && windows.labels().is_empty(), "looking changes nothing there");
    assert!(net.get("laptop").lets_in.is_empty() && net.get("gpu-box").lets_in.is_empty());

    let mut told = 0;
    laptop.introduce(&mut plan, |_| told += 1);
    assert_eq!((told, plan.count(Way::Works)), (4, 6), "{:?}", plan.links);
    // Each side has the others saved and checked, with a key of its own and the host key of the card.
    for (eva, names) in [(&gpu, ["laptop", "windows-box"]), (&windows, ["gpu-box", "laptop"])] {
        assert_eq!(eva.list().iter().map(|m| m.label.as_str()).collect::<Vec<_>>(), names);
        for m in eva.list() {
            let record = eva.system(&m.target).unwrap();
            assert!(record.own_key && record.last_check.unwrap().reachable, "{}", m.label);
            assert_eq!(Some(record.place.unwrap().key), fingerprint(&net.get(names[usize::from(names[1] == m.label)]).key));
        }
    }
    assert!(gpu.windows("mila@192.0.2.20") && !windows.windows("mila@192.0.2.10"));
    // The second time there is nothing left to do, and nobody gets a key twice.
    let again = laptop.together("laptop");
    assert_eq!(again.count(Way::Works), 6, "{:?}", ways(&again));
    assert_eq!(net.get("windows-box").lets_in.len(), 1);
}

#[test]
fn a_direction_that_cannot_be_made_says_why_and_the_others_go_on() {
    let (net, laptop, gpu, _) = three();
    net.change("laptop", |c| c.ssh = false);
    net.change("windows-box", |c| c.eva = None);
    let mut plan = laptop.together("laptop");
    assert_eq!(plan.missing(), 1, "{:?}", ways(&plan));
    let why = |from: &str, to: &str| plan.links.iter().find(|l| l.from == from && l.to == to).unwrap().why.clone().unwrap();
    let off = why("gpu-box", "laptop");
    assert!(off.starts_with("This computer (laptop) takes no sign-ins"), "{off}");
    assert_eq!(plan.computers[0].why.as_ref(), Some(&off), "said once, for this computer");
    assert!(why("windows-box", "gpu-box").contains("no eva command on windows-box"));
    let stamp = plan.stamp();
    laptop.introduce(&mut plan, |_| {});
    assert_eq!(gpu.labels()["mila@192.0.2.20"], "windows-box");
    assert_ne!(plan.stamp(), stamp);
}

#[test]
fn only_a_computer_with_the_key_of_the_card_is_saved_and_a_known_one_is_never_replaced() {
    let (net, laptop, gpu, _) = three();
    let mut card = laptop.together("laptop").computers[2].card.clone().unwrap();
    assert_eq!((card.name.as_str(), card.windows, card.addresses[0].as_str()), ("windows-box", true, "192.0.2.20"));
    // Another computer has that address now.
    net.change("windows-box", |c| c.key = public_key("another"));
    assert_eq!(gpu.introduced(&Ask::Check { card: card.clone() }), Err(No::OtherKey));
    assert_eq!(gpu.introduced(&Ask::Finish { card: card.clone() }), Err(No::OtherKey));
    // The person of gpu-box knows windows-box with this other key. A card does not change that.
    net.knows("gpu-box", "windows-box", &gpu);
    gpu.check("mila@192.0.2.20").unwrap();
    net.change("windows-box", |c| c.key = public_key("windows-box"));
    assert_eq!(gpu.introduced(&Ask::Finish { card: card.clone() }), Err(No::OtherKey));
    assert_eq!(gpu.labels().len(), 1);

    // Nothing in a card reaches a command unless it is a plain name, address or key.
    let good = card.clone();
    for (field, bad) in [("user", "-oProxyCommand=x"), ("user", "mi la"), ("name", "a;b"), ("key", "ssh-ed25519 AAAA"), ("key", "command=\"x\" ssh-ed25519 AAAA")] {
        card = good.clone();
        *match field { "user" => &mut card.user, "name" => &mut card.name, _ => &mut card.key } = bad.into();
        assert!(!Ask::Check { card: card.clone() }.ok(), "{bad}");
    }
    for bad in ["localhost", "127.0.0.1", "0.0.0.0", "-x", "a b", "mila@x"] {
        card = Card { addresses: vec![bad.into()], ..good.clone() };
        assert!(!card.ok(), "{bad}");
    }
    let print = good.print();
    for bad in [format!("command=\"x\" {}", public_key("k")), format!("{} a\n{} b", public_key("k"), public_key("l")), public_key("k"), format!("{} from=\"x\"", public_key("k"))] {
        assert!(!Ask::LetIn { print: print.clone(), key: bad.clone() }.ok(), "{bad}");
    }
    // A tab and a line break would make a second line in the list of another computer, or in the
    // list of host keys of this one.
    let two = format!("{}\n{}", public_key("k"), public_key("l").replace(' ', "\t"));
    assert!(!Ask::LetIn { print: print.clone(), key: format!("{two} eva-0123") }.ok());
    for bad in [format!("{}\n*\t{}", good.key, public_key("l").replace(' ', "\t")), format!("{}\r", good.key), good.key.replace(' ', "  "), good.key.replace(' ', "\t")] {
        assert!(!Ask::Check { card: Card { key: bad.clone(), ..good.clone() } }.ok(), "{bad:?}");
    }
    assert!(Ask::LetIn { print, key: format!("{} eva-0123", public_key("k")) }.ok());
}

#[test]
fn another_computer_that_signs_in_there_opens_the_door_after_one_yes() {
    let (net, laptop, gpu, windows) = three();
    // As it was: gpu-box has windows-box saved, never checked, and reaches the laptop.
    gpu.save("windows", "mila@192.0.2.20").unwrap();
    net.knows("gpu-box", "laptop", &gpu);
    gpu.check("mila@192.0.2.5").unwrap();
    laptop.check("mila@192.0.2.20").unwrap();
    let again = |yes, confirmed| Request { address: "mila@192.0.2.20", again: true, here: "gpu-box", yes, confirmed, terminal: true, ..Request::default() };
    // The key is new here, so the person looks at it, whatever was said before. The laptop knows it
    // under another name, and that is said.
    let ask = gpu.connect(again(Yes::Before, None)).unwrap();
    assert_eq!((ask.state, &ask.fingerprint), (State::NewKey, &fingerprint(&public_key("windows-box"))), "{ask:?}");
    assert!(ask.text.contains("laptop knows this key, but as windows-box (192.0.2.20). That can be another computer."), "{}", ask.text);
    gpu.rename("mila@192.0.2.20", "Windows-Box").unwrap();
    let ask = gpu.connect(again(Yes::No, None)).unwrap();
    assert!(ask.state == State::NewKey && ask.text.contains("laptop signs in to windows-box (192.0.2.20) already and knows the same key."), "{}", ask.text);
    assert!(ask.line.is_none(), "the laptop will add the key, so nothing is pasted");
    assert!(net.get("windows-box").lets_in.is_empty(), "nothing before the yes");
    assert_eq!(gpu.connect(again(Yes::No, ask.fingerprint.as_deref())).unwrap().state, State::Connected);
    let record = gpu.system("mila@192.0.2.20").unwrap();
    assert!(record.own_key && record.os == Some(RemoteOs::Windows));
    assert!(windows.labels().is_empty(), "windows-box itself was not asked for anything");
}

#[test]
fn the_keys_of_the_person_are_tried_also_when_eva_has_one_that_nobody_knows() {
    let net = Net::default();
    let laptop = net.add("laptop", "192.0.2.5", false, true).unwrap();
    net.add("windows-box", "192.0.2.20", true, false);
    let host = net.knows("laptop", "windows-box", &laptop);
    // An earlier try made it and never got it there.
    laptop.own_public_key(&host).unwrap();
    let again = |yes| Request { address: &host, again: true, here: "laptop", yes, terminal: true, ..Request::default() };
    let ask = laptop.connect(again(Yes::No)).unwrap();
    assert_eq!((ask.state, ask.through.as_deref()), (State::AddKey, None), "{}", ask.text);
    assert!(net.get("windows-box").lets_in.is_empty());
    // A yes to another question counts for nothing.
    assert_eq!(laptop.connect(again(Yes::To("0123456789abcdef"))).unwrap(), ask);
    assert!(net.get("windows-box").lets_in.is_empty());
    assert_eq!(laptop.connect(again(Yes::To(ask.stamp.as_deref().unwrap()))).unwrap().state, State::Connected);
    assert!(laptop.system(&host).unwrap().own_key && net.get("windows-box").lets_in.len() == 1);
}

/// gpu-box reaches the laptop, and the laptop reaches old-box. The person of gpu-box wants to sign
/// in to workstation at 192.0.2.40.
fn with_old_box() -> (Net, Eva, Eva) {
    let net = Net::default();
    let laptop = net.add("laptop", "192.0.2.5", false, true).unwrap();
    let gpu = net.add("gpu-box", "192.0.2.10", false, true).unwrap();
    net.add("old-box", "192.0.2.30", false, true);
    net.knows("laptop", "old-box", &laptop);
    laptop.check("mila@192.0.2.30").unwrap();
    net.knows("gpu-box", "laptop", &gpu);
    gpu.check("mila@192.0.2.5").unwrap();
    gpu.save("workstation", WORKSTATION).unwrap();
    (net, laptop, gpu)
}

const WORKSTATION: &str = "mila@192.0.2.40";

fn to_workstation<'a>(yes: Yes<'a>, confirmed: Option<&'a str>) -> Request<'a> {
    Request { address: WORKSTATION, again: true, here: "gpu-box", yes, confirmed, terminal: true, ..Request::default() }
}

#[test]
fn a_computer_that_shows_the_key_of_another_known_one_is_never_taken_for_the_one_that_is_meant() {
    let (net, _, gpu) = with_old_box();
    // old-box answers at the address of workstation, and says that it is workstation.
    net.add("impostor", "192.0.2.40", false, false);
    net.change("impostor", |c| c.key = public_key("old-box"));
    net.change("old-box", |c| c.calls_itself = "workstation".into());
    let ask = gpu.connect(to_workstation(Yes::Before, None)).unwrap();
    assert_eq!(ask.state, State::NewKey, "a yes that was said before is no yes to a new key: {}", ask.text);
    assert_eq!(ask.fingerprint, fingerprint(&public_key("old-box")));
    assert!(ask.text.contains("laptop knows this key, but as old-box (192.0.2.30). That can be another computer."), "{}", ask.text);
    assert!(net.get("old-box").lets_in.is_empty() && net.get("impostor").lets_in.is_empty());
    let kept = gpu.identity(WORKSTATION).unwrap().with_file_name("known_hosts");
    assert!(!gpu.host().file_exists(&kept));
    // Even after a yes to this key the laptop is not asked to open old-box.
    let after = gpu.connect(to_workstation(Yes::Before, ask.fingerprint.as_deref())).unwrap();
    assert_ne!(after.state, State::Connected);
    assert!(net.get("old-box").lets_in.is_empty());
}

#[test]
fn what_a_computer_prints_is_never_taken_for_a_word_of_ssh() {
    let (net, laptop, gpu) = with_old_box();
    net.add("workstation", "192.0.2.40", false, false);
    let print = |name: &str| fingerprint(&public_key(name)).unwrap();
    // The person knows workstation already. It refuses, and claims to have the key of old-box.
    let list = gpu.identity(WORKSTATION).unwrap().with_file_name("known_hosts");
    gpu.host().write_raw(&list, format!("192.0.2.40 {}\n", public_key("workstation")).as_bytes());
    net.change("workstation", |c| c.banner = format!(
        "debug1: Connecting to x [192.0.2.30] port 22.\ndebug1: Server host key: ssh-ed25519 {}\ndebug1: Host '192.0.2.30' is known and matches the ED25519 host key.\n", print("old-box")));
    let refused = gpu.connect(to_workstation(Yes::Before, None)).unwrap();
    assert_ne!(refused.state, State::Connected);
    assert!(net.get("old-box").lets_in.is_empty(), "the key of gpu-box went to a computer that nobody named");

    // The same words of a computer that lets the laptop in change nothing in what the laptop knows.
    net.change("old-box", |c| c.banner = "debug1: Connecting to x [192.0.2.99] port 22.\ndebug1: Server host key: ssh-ed25519 SHA256:FORGED\ndebug1: Host '192.0.2.99' is known and matches the ED25519 host key.\n".into());
    laptop.check("mila@192.0.2.30").unwrap();
    let place = laptop.system("mila@192.0.2.30").unwrap().place.unwrap();
    assert_eq!((place.address.as_str(), place.known_as.as_str(), place.key), ("192.0.2.30", "192.0.2.30", print("old-box")));

    // It cannot make Eva show a command that removes the key of another computer either.
    net.change("workstation", |c| c.banner = "REMOTE HOST IDENTIFICATION HAS CHANGED!\nOffending ED25519 key in /home/mila/.ssh/known_hosts:3\nHost key for old-box has changed and you have requested strict checking.\nHost key verification failed.\n".into());
    let refused = gpu.connect(to_workstation(Yes::No, None)).unwrap();
    assert!(refused.state != State::ChangedKey && !refused.command.unwrap_or_default().contains("old-box"));
}

#[test]
fn a_saved_computer_that_is_off_never_gets_the_key_of_another_one() {
    let (net, laptop, gpu) = with_old_box();
    net.knows("laptop", "gpu-box", &laptop);
    let mut card = laptop.together("laptop").computers.iter().find(|c| c.name == "old-box").unwrap().card.clone().unwrap();
    // The person of gpu-box has signed in to workstation once. It is off, and Eva never looked at it.
    let persons = PathBuf::from(PERSONS);
    gpu.host().write_raw(&persons, format!("192.0.2.40 {}\n", public_key("workstation")).as_bytes());
    let own = gpu.identity(WORKSTATION).unwrap().with_file_name("known_hosts");
    // old-box claims its address, or only its name.
    card.addresses.insert(0, "192.0.2.40".into());
    assert_eq!(gpu.introduced(&Ask::Check { card: card.clone() }), Err(No::OtherKey));
    // Nobody has signed in there yet: then it is not known which computer that is.
    gpu.host().write_raw(&persons, b"");
    assert_eq!(gpu.introduced(&Ask::Finish { card: card.clone() }), Err(No::NotChecked));
    assert!(!gpu.host().file_exists(&own) && gpu.labels().len() == 2);

    gpu.remove(WORKSTATION).unwrap();
    gpu.save("workstation", "mila@workstation.local").unwrap();
    card.addresses = vec!["192.0.2.30".into(), "workstation.local".into()];
    let Value::String(key) = gpu.introduced(&Ask::Key { card: card.clone() }).unwrap() else { panic!() };
    net.change("old-box", |c| c.lets_in.push(key));
    gpu.introduced(&Ask::Finish { card }).unwrap();
    // It is a new computer here, and the saved one stays as it was.
    assert_eq!(gpu.labels()["mila@192.0.2.30"], "old-box");
    assert_eq!(gpu.labels()["mila@workstation.local"], "workstation");
    assert!(gpu.system("mila@workstation.local").is_none_or(|r| r.place.is_none()));
}

#[test]
fn a_saved_computer_is_recognised_by_the_key_that_the_person_accepted() {
    let (net, laptop, gpu, _) = three();
    let card = laptop.together("laptop").computers[2].card.clone().unwrap();
    // gpu-box knows it only by the list of its person, under its own name, and it has moved since.
    gpu.save("win", "mila@192.0.2.20").unwrap();
    gpu.host().write_raw(&PathBuf::from(PERSONS), format!("192.0.2.20 {}\n", public_key("windows-box")).as_bytes());
    let Value::String(key) = gpu.introduced(&Ask::Key { card: card.clone() }).unwrap() else { panic!() };
    net.change("windows-box", |c| c.lets_in.push(key));
    gpu.introduced(&Ask::Finish { card }).unwrap();
    assert_eq!(gpu.labels().into_iter().collect::<Vec<_>>(), [("mila@192.0.2.20".to_owned(), "win".to_owned())]);
}

#[test]
fn the_remark_of_a_key_is_always_evas_own() {
    for remark in ["me@laptop", "eva-1234", "nothing"] {
        let line = eva_line(&format!("{} {remark}", public_key("k")).replace('@', "-")).unwrap();
        let (key, own) = line.rsplit_once(" eva-").unwrap();
        assert_eq!((key, own.len()), (public_key("k").as_str(), 16));
        assert!(own.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    let named = eva_line(&format!("{} eva-0123456789abcdef-My_Laptop", public_key("k"))).unwrap();
    let (key, own) = named.rsplit_once(" eva-").unwrap();
    let (hex, computer) = own.split_once('-').unwrap();
    assert_eq!((key, hex.len(), computer), (public_key("k").as_str(), 16, "My-Laptop"));
    assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(eva_line(&public_key("k")), None);
}

#[test]
fn a_computer_that_nobody_signed_in_to_is_never_sent_to_another_address() {
    let (net, laptop, gpu) = with_old_box();
    // Both persons say workstation, and the one that the laptop knows calls itself that as well.
    net.change("old-box", |c| c.calls_itself = "workstation".into());
    let mut card = laptop.together("laptop").computers.iter().find(|c| c.name == "old-box").unwrap().card.clone().unwrap();
    card.name = "workstation".into();
    gpu.remove(WORKSTATION).unwrap();
    gpu.save("workstation", "mila@workstation.local").unwrap();
    assert!(card.addresses.contains(&"workstation.local".to_owned()));
    let key = gpu.own_public_key("mila@workstation.local").unwrap().0;
    net.change("old-box", |c| c.lets_in.push(key));
    assert_eq!(gpu.introduced(&Ask::Finish { card: card.clone() }), Err(No::NoAnswer));
    assert!(gpu.system("mila@workstation.local").is_none_or(|r| r.place.is_none()));
    // At the address that the person saved it is the right one.
    let own = net.get("old-box");
    net.0.lock().unwrap().insert("workstation", own);
    net.change("workstation", |c| c.address = "192.0.2.30");
    gpu.introduced(&Ask::Finish { card }).unwrap();
}

#[test]
fn a_computer_installed_again_is_not_saved_a_second_time() {
    let (net, laptop, gpu) = with_old_box();
    gpu.save("old-box", "mila@old-box.local").unwrap();
    let list = gpu.identity("mila@old-box.local").unwrap().with_file_name("known_hosts");
    gpu.host().write_raw(&list, format!("old-box.local {}\n", public_key("before")).as_bytes());
    let card = laptop.together("laptop").computers.iter().find(|c| c.name == "old-box").unwrap().card.clone().unwrap();
    gpu.system("mila@old-box.local").iter().for_each(|r| assert!(r.place.is_none()));
    let mut lists = gpu.known_keys("mila@old-box.local");
    assert_eq!(lists.pop(), fingerprint(&public_key("before")));
    assert_eq!(gpu.introduced(&Ask::Finish { card }), Err(No::OtherKey));
    assert_eq!(gpu.labels().values().filter(|l| l.starts_with("old-box")).count(), 1);
    drop(net);
}

#[test]
fn a_helper_that_can_mean_another_computer_waits_for_a_yes_of_its_own() {
    let (net, laptop, gpu) = with_old_box();
    // The laptop calls old-box what gpu-box calls another address, and both show one key.
    laptop.rename("mila@192.0.2.30", "workstation").unwrap();
    net.add("workstation", "192.0.2.40", false, false);
    net.change("workstation", |c| c.key = public_key("old-box"));
    let new = gpu.connect(to_workstation(Yes::No, None)).unwrap();
    assert!(new.state == State::NewKey && new.text.contains("That can be another computer."), "{}", new.text);
    let ask = gpu.connect(to_workstation(Yes::No, new.fingerprint.as_deref())).unwrap();
    assert!(ask.state == State::AddKey && ask.text.contains("192.0.2.30"), "{}", ask.text);
    assert!(net.get("old-box").lets_in.is_empty());
}

//! With made-up programs. `tests/who_asks.rs` tries the real ones.
use super::*;
use std::collections::HashMap;
use std::net::IpAddr;

const EVA: u32 = 100;

/// Programs by number: who started them, and their command line.
#[derive(Default)]
struct Made {
    programs: HashMap<u32, (u32, &'static str)>,
    marked: Vec<u32>,
    in_service: Vec<u32>,
    /// Who holds the connection, and whether they have closed it.
    behind: Vec<u32>,
    closed: bool,
    /// Another connection has the same address at its end.
    twice: bool,
    unseen: Option<Unseen>,
    /// This one gets another parent when Eva looks at it for the second time.
    moves: Option<(u32, std::sync::atomic::AtomicUsize)>,
}

impl Made {
    fn new(more: &[(u32, u32, &'static str)]) -> Self {
        let usual = [(EVA, 1, "/home/user/.local/bin/eva-d"), (50, 1, "sshd"), (51, 50, "-zsh")];
        Self { programs: usual.iter().chain(more).map(|(pid, parent, line)| (*pid, (*parent, *line))).collect(), ..Self::default() }
    }

    fn who(&self, pid: u32) -> Caller {
        who(self, EVA, &[60], pid, true)
    }
}

impl Programs for Made {
    fn parent(&self, pid: u32) -> Option<u32> {
        if self.moves.as_ref().is_some_and(|(one, looks)| *one == pid && looks.fetch_add(1, Ordering::Relaxed) % 2 == 1) {
            return Some(1);
        }
        self.programs.get(&pid).map(|program| program.0)
    }
    fn words(&self, pid: u32) -> Vec<String> {
        self.programs.get(&pid).map(|program| program.1.split(' ').map(String::from).collect()).unwrap_or_default()
    }
    fn is_marked(&self, pid: u32) -> bool {
        self.marked.contains(&pid)
    }
    fn is_in_her_service(&self, pid: u32) -> bool {
        self.in_service.contains(&pid)
    }
    fn behind(&self, _: SocketAddr, _: u16) -> Vec<u32> {
        self.behind.clone()
    }
    fn her_ends(&self, _: SocketAddr, _: u16) -> Vec<bool> {
        vec![!self.closed; self.twice as usize + 1]
    }
    fn is_here(&self, peer: SocketAddr) -> bool {
        peer.ip().is_loopback()
    }
    fn unseen(&self, _: SocketAddr, _: u16) -> Unseen {
        self.unseen.clone().unwrap_or(Unseen::Hidden)
    }
}

const PERSON: Caller = Caller::Person;

#[test]
fn what_an_agent_started_is_known_through_every_layer() {
    let made = Made::new(&[
        (200, EVA, "sh -c python3 check.py"), (201, 200, "python3 check.py"), (202, 201, "sh -c env -i eva level turbo"), (203, 202, "eva level turbo"),
        // A coding tool in a Work session, and one that `wb` started from a person's terminal.
        (210, EVA, "claude"), (211, 210, "curl"),
        (220, 51, "wb run demo"), (221, 220, "claude"), (222, 221, "eva lanes use demo"),
        // Eva in a terminal, with and without a word.
        (230, 51, "/usr/local/bin/eva run Hi"), (231, 230, "curl"), (240, 51, "eva"), (241, 240, "eva settings set a b"),
        (250, 51, "C:\\Eva\\eva.exe --json chat"), (251, 250, "curl.exe"),
    ]);
    for pid in [200, 201, 202, 203, 211, 222, 231, 241, 251] {
        assert_eq!(made.who(pid), Caller::Agent, "{pid}");
    }
}

/// An agent could put so many programs between itself and its request that a look with a limit
/// never came to Eva.
#[test]
fn no_line_of_programs_is_too_long_to_see_who_started_it() {
    let line = |from: u32, top: u32| (0..5000).map(|n| (from + n, if n == 0 { top } else { from + n - 1 }, "sh")).collect::<Vec<_>>();
    let mut made = Made::new(&[line(1000, EVA), line(10_000, 51), line(20_000, 60), vec![(60, EVA, "-zsh"), (220, 51, "wb run demo")], line(30_000, 220)].concat());
    assert_eq!(made.who(5999), Caller::Agent);
    assert_eq!(made.who(34_999), Caller::Agent, "a run of `wb` in a terminal");
    assert_eq!((made.who(14_999), made.who(24_999)), (PERSON, PERSON), "a terminal and one in Eva's page");
    // One of them ends while Eva looks, so that the line seems to end there.
    made.programs.remove(&3000);
    made.moves = Some((3001, 0.into()));
    assert_eq!(made.who(5999), Caller::Gone);
    // On some computers the programs of other accounts cannot be seen. That is the end of the line.
    let hidden = Made { programs: [(EVA, (1, "eva-d")), (51, (50, "-zsh")), (300, (51, "eva"))].into(), ..Made::default() };
    assert_eq!(hidden.who(300), PERSON);
}

#[test]
fn a_person_is_never_taken_for_an_agent() {
    let made = Made::new(&[
        // Their terminal, their script and their browser.
        (300, 51, "eva level turbo"), (301, 51, "sh deploy.sh"), (302, 301, "eva setup --yes"), (303, 1, "firefox"), (304, 303, "firefox -contentproc"),
        // What `eva open` and the like start, a terminal in Eva's own page, and `eva run` itself.
        (310, 51, "eva open"), (311, 310, "firefox"), (60, EVA, "-zsh"), (321, 60, "eva level turbo"), (322, 51, "eva run Hi"),
    ]);
    for pid in [300, 301, 302, 303, 304, 311, 60, 321, 322, EVA] {
        assert_eq!(made.who(pid), PERSON, "{pid}");
    }
    let made = Made::new(&[(62, EVA, "-zsh"), (330, 62, "eva level turbo")]);
    assert_eq!(made.who(330), Caller::Agent, "a shell that nobody opened in the page");
}

#[test]
fn a_program_that_cut_itself_loose_is_still_known() {
    let mut made = Made::new(&[(400, 1, "eva level turbo"), (401, 1, "python3"), (402, 401, "eva level turbo"), (403, 1, "firefox")]);
    assert_eq!(made.who(400), PERSON);
    made.in_service = vec![400];
    made.marked = vec![401, 403];
    assert_eq!(made.who(400), Caller::Agent, "it belongs to Eva's service");
    assert_eq!(made.who(402), Caller::Agent, "what started it carries the mark");
    // The browser that `eva open` started carries the mark too, so on the network it does not count.
    assert_eq!(who(&made, EVA, &[], 403, false), PERSON);
    assert_eq!(made.who(999), Caller::Gone);
}

/// `tmux` cuts itself loose from the terminal that starts it. In the terminal of the page it is the
/// person's while Eva was started by hand. As a service she cannot tell it from an agent that did
/// the same, so there the safe answer counts.
#[test]
fn tmux_in_the_terminal_of_the_page_is_the_persons_unless_eva_is_a_service() {
    let mut made = Made::new(&[(60, EVA, "-zsh"), (80, 60, "tmux"), (81, 1, "tmux: server"), (82, 81, "-zsh"), (83, 82, "eva settings set a b"), (500, 1, "sh"), (501, 500, "eva settings set a b")]);
    assert_eq!((made.who(80), made.who(83)), (PERSON, PERSON));
    made.in_service = vec![81, 82, 83, 500, 501];
    assert_eq!((made.who(80), made.who(83), made.who(501)), (PERSON, Caller::Agent, Caller::Agent));
}

/// The mark in a terminal that a phone opened says that a person types there. Everything else that
/// Eva starts carries the plain one.
#[test]
fn the_mark_of_a_terminal_that_a_phone_opened_is_no_agents() {
    let marks = super::computer::marks_an_agent;
    assert!(marks("EVA_STARTED_BY_EVA=1") && marks("EVA_STARTED_BY_EVA=yes"));
    assert!(!marks(&format!("EVA_STARTED_BY_EVA={}", eva_worklevel::A_PERSON_TYPES)));
    assert!(!marks("EVA_STARTED_BY_EVA=") && !marks("EVA_HOME=1") && !marks("EVA_STARTED_BY_EVA"));
}

/// A program that sends its request and ends at once is not found. That is no way in, and a tunnel
/// of another account, which is not found either, still brings the person's phone.
#[test]
fn who_sends_and_ends_at_once_does_not_pass() {
    let mut made = Made::new(&[(200, EVA, "sh check.sh"), (300, 51, "firefox"), (70, 1, "/usr/local/bin/tunnel")]);
    let mut asks = |holders: &[u32], closed, unseen: Unseen| {
        (made.behind, made.closed, made.unseen) = (holders.to_vec(), closed, Some(unseen));
        behind(&made, ([127, 0, 0, 1], 50001).into(), 4310, |pid| who(&made, EVA, &[], pid, false))
    };
    assert_eq!(asks(&[], true, Unseen::Hidden), Caller::Gone);
    assert_eq!(asks(&[999], true, Unseen::Hidden), Caller::Gone);
    assert_eq!(asks(&[300], false, Unseen::Hidden), PERSON);
    assert_eq!(asks(&[300, 200], false, Unseen::Hidden), Caller::Agent, "both hold it");
    // Nobody shows it as its own. Only a tunnel, or a program that turns out to be the person's, passes.
    assert_eq!(asks(&[], false, Unseen::Hidden), Caller::Hidden);
    assert_eq!(asks(&[], false, Unseen::OfAnotherAccount), Caller::Unknown);
    assert_eq!(asks(&[], false, Unseen::By(vec![70])), PERSON);
    assert_eq!(asks(&[], false, Unseen::By(vec![200])), Caller::Agent);
    assert_eq!(asks(&[], false, Unseen::By(vec![999])), Caller::Hidden);
    assert_eq!(asks(&[], false, Unseen::By(vec![300, 200])), Caller::Hidden, "Linux names every program that it could be");
    assert_eq!(asks(&[], false, Unseen::By(vec![300, 999])), Caller::Hidden, "one of them has ended");
    made.twice = true;
    made.behind = vec![300];
    let twice = behind(&made, ([127, 0, 0, 1], 50001).into(), 4310, |pid| who(&made, EVA, &[], pid, false));
    assert_eq!(twice, Caller::Hidden, "the program that Eva finds may hold the other one");
    let elsewhere = behind(&made, ([192, 0, 2, 10], 50001).into(), 4310, |_| Caller::Agent);
    assert_eq!(elsewhere, Caller::Unknown, "another computer is not looked for here");
}

/// What tells Eva nothing is not a yes: a request on her own socket always comes from this computer.
#[test]
fn a_caller_that_left_the_socket_does_not_pass() {
    let door = Door {
        programs: Arc::new(Made::new(&[])),
        terminal: Arc::new(eva_terminal::TerminalManager::new(eva_terminal::TerminalConfig::default())),
        port: 4310,
    };
    assert_eq!(door.caller(Some(Peer(None)), None, false), Caller::Gone);
    assert_eq!(door.caller(Some(Peer(Some(999))), None, false), Caller::Gone);
}

/// An Eva under test, started by the tests that an agent of another Eva runs.
#[test]
fn what_both_come_from_says_nothing() {
    let made = Made {
        programs: [(1, (0, "init")), (10, (1, "eva-d")), (11, (10, "sh")), (12, (11, "cargo test")), (EVA, (12, "eva-d")), (13, (12, "curl")), (14, (EVA, "sh"))].into(),
        ..Made::default()
    };
    assert_eq!(made.who(12), PERSON);
    assert_eq!(made.who(13), PERSON);
    assert_eq!(made.who(14), Caller::Agent);
}

#[test]
fn agents_keep_what_their_own_tools_need() {
    let may = |method: Method, path: &str| is_for_agents(&method, path);
    for path in ["/api/overview", "/api/local/work-level", "/api/asking-off", "/api/local/caller"] {
        assert!(may(Method::GET, path), "{path}");
    }
    for path in ["/api/local/mcp", "/api/local/mcp/chat", "/api/evidence/check", "/api/wb/launch", "/api/runs/run-1/reply", "/api/memory/patch", "/api/spaces"] {
        assert!(may(Method::POST, path), "{path}");
        assert!(!may(Method::DELETE, path), "{path}");
    }
    assert!(!may(Method::GET, "/api/local/phone/pair"));
    for path in [
        "/api/asking-off", "/api/chat-mode", "/api/approvals/7/decide", "/api/local/work-sessions/ws-1/decide", "/api/local/phone/pair", "/api/local/mcp-servers", "/api/local/mcp/other", "/api/dots/eva/chat",
        "/api/runs//reply", "/api/runs/a/b/reply", "/api/local/terminal/sessions", "/api/a-new-one",
    ] {
        assert!(!may(Method::POST, path), "{path}");
    }
    assert!(!may(Method::PUT, "/api/local/work-level"));
}

#[test]
fn linux_names_the_service_and_the_two_ends_of_a_connection() {
    use super::computer::linux::*;
    let mine = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/eva-d.service\n";
    let mine = unit_in(mine).unwrap();
    assert!(is_hers(&mine) && is_within(&mine, &mine) && is_within(&format!("{mine}/build"), &mine));
    assert!(!is_within("/user.slice/user-1000.slice/session-3.scope", &mine) && !is_within(&format!("{mine}x"), &mine));
    for shared in ["/user.slice/user-1000.slice/session-3.scope", "/", "/system.slice/ssh.service"] {
        assert!(!is_hers(shared), "{shared}");
    }
    assert_eq!(unit_in("12:cpu:/x\n1:name=systemd:/system.slice/eva-d.service\n").as_deref(), Some("/system.slice/eva-d.service"));
    let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
        \x20  0: 0100007F:10D6 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 11 1\n\
        \x20  1: 0100007F:C001 0100007F:10D6 01 00000000:00000000 00:00000000 00000000  1000        0 22 1\n\
        \x20  2: 0100007F:10D6 0100007F:C001 01 00000000:00000000 00:00000000 00000000  1000        0 33 1\n\
        \x20  3: 0100007F:C002 0100007F:10D6 06 00000000:00000000 00:00000000 00000000     0        0 0 1\n";
    let from = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));
    assert_eq!(sockets_in(table, from(0xC001), 4310), ["socket:[22]"]);
    assert!(sockets_in(table, from(0xC002), 4310).is_empty(), "already closed");
    let other = SocketAddr::from(([192, 0, 2, 10], 0xC001));
    assert!(sockets_in(table, other, 4310).is_empty() && her_ends_in(table, other, 4310).is_empty(), "the same port at another address");
    let left = table.replace("0100007F:10D6 0100007F:C001 01", "0100007F:10D6 0100007F:C001 08");
    assert_eq!((her_ends_in(table, from(0xC001), 4310), her_ends_in(&left, from(0xC001), 4310)), (vec![true], vec![false]));
    assert!(her_ends_in(&left, from(0xC005), 4310).is_empty(), "what Eva does not see tells nothing");
    assert_eq!((account_in(table, from(0xC001), 4310), account_in(table, from(0xC005), 4310)), (Some(1000), None));
    assert_eq!(account_in(table, from(0xC002), 4310), None, "closed, so it is not one of account 0");
    // The newer kind of address, and the older one written as the newer.
    let six = "sl\n 0: 00000000000000000000000001000000:C001 00000000000000000000000001000000:10D6 01 0:0 0:0 0 1000 0 44 1\n\
        \x20 1: 0000000000000000FFFF00000100007F:C003 0000000000000000FFFF00000100007F:10D6 01 0:0 0:0 0 1000 0 55 1\n";
    assert_eq!(sockets_in(six, SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, 0xC001)), 4310), ["socket:[44]"]);
    assert_eq!(sockets_in(six, from(0xC003), 4310), ["socket:[55]"]);
    let lent = "demo:100000:65536\nother:165536:65536\n";
    assert!(is_lent(lent, 100_000) && is_lent(lent, 200_000) && !is_lent(lent, 0) && !is_lent(lent, 1000) && !is_lent(lent, 231_072));
    assert_eq!(account_of("Name:\tdemo\nUmask:\t0022\nUid:\t1000\t1000\t1000\t1000\n"), Some(1000));
    assert_eq!(parent_in("201 (sh) S 200 201 201 0"), Some(200));
    assert_eq!(parent_in("201 (a) S 7 (b) S 200 201 201 0"), Some(200), "a name that looks like the rest");
}

/// A program that moves its connection all the time is not found among those that hold one. It
/// passed on Linux because a login over SSH does not show what it holds, and is the person's.
#[test]
fn linux_looks_for_a_hidden_connection_where_it_was_opened() {
    use super::computer::linux::*;
    let text = "ESTAB  0 0 127.0.0.1:50001 127.0.0.1:4310 cgroup:/user.slice/session-3.scope\n\
        CLOSE-WAIT 0 0 [::1]:50002 [::1]:4310 cgroup:/user.slice/session-4.scope \n\
        ESTAB 0 0 [::ffff:127.0.0.1]:50003 [::ffff:127.0.0.1]:4310 cgroup:/a\nESTAB 0 0 [fe80::1]%eth0:50004 [fe80::1]%eth0:4310 cgroup:/b\n\
        ESTAB 0 0 127.0.0.1:50005 127.0.0.1:4310 cgroup:unreachable:1f\nESTAB 0 0 127.0.0.1:50006 127.0.0.1:4310\nESTAB 0 0 127.0.0.1:50007 127.0.0.1:4311 cgroup:/c\nESTAB 0 0 127.0.0.1:50008 127.0.0.1:4310 cgroup:/\n";
    let from = |peer: &str| group_in(text, peer.parse().unwrap(), 4310);
    let found = ["127.0.0.1:50001", "[::1]:50002", "127.0.0.1:50003", "[fe80::1]:50004"].map(from);
    assert_eq!(found.map(Option::unwrap), ["/user.slice/session-3.scope", "/user.slice/session-4.scope", "/a", "/b"]);
    for peer in ["127.0.0.1:50005", "127.0.0.1:50006", "127.0.0.1:50007", "127.0.0.1:50008", "192.0.2.10:50001"] {
        assert_eq!(from(peer), None, "{peer}");
    }

    let (eva, ssh) = ("/user.slice/session-3.scope", "/user.slice/session-4.scope");
    let could = |group, its, shows| could_be(group, Some(eva), Some(its), shows);
    assert!(could(Some(ssh), ssh, false), "the login that brings a tunnel");
    assert!(!could(Some(ssh), ssh, true) && !could(Some(ssh), eva, false) && !could(Some(ssh), eva, true));
    assert!(could(Some(eva), eva, true) && could(Some(eva), eva, false), "an agent of Eva could hide there");
    assert!(!could(Some(eva), ssh, false), "a login elsewhere is no excuse");
    assert!(could(None, ssh, true) && could(None, eva, true), "nothing is known, so nobody is left out");
}

/// The real computer: a connection of this test, and this test itself.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
#[test]
fn this_computer_names_the_program_behind_a_connection() {
    let me = std::process::id();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hers = listener.local_addr().unwrap().port();
    let ours = std::net::TcpStream::connect(("127.0.0.1", hers)).unwrap();
    let (_kept, peer) = listener.accept().unwrap();
    assert_eq!(ThisComputer.behind(peer, hers), [me]);
    assert!(ThisComputer.behind(peer, hers.wrapping_add(1)).is_empty());
    // Linux can repeat a row when listeners open between reads of /proc/net/tcp.
    // Only this test knows it holds both ends. Eva still treats two matches as hidden.
    let mut ends = ThisComputer.her_ends(peer, hers);
    for _ in 0..2 {
        if !cfg!(target_os = "linux") || ends != [true, true] {
            break;
        }
        ends = ThisComputer.her_ends(peer, hers);
    }
    assert_eq!(ends, [true]);
    let same_port = |ip: IpAddr| SocketAddr::new(ip, peer.port());
    assert!(ThisComputer.behind(same_port([192, 0, 2, 10].into()), hers).is_empty(), "the same port at another address");
    assert!(ThisComputer.is_here(peer) && !ThisComputer.is_here(same_port([192, 0, 2, 10].into())));
    assert!(!ThisComputer.is_here(same_port("2001:db8::10".parse().unwrap())));
    // The Mac's own address of a single network counts only together with its interface.
    #[cfg(target_os = "macos")]
    assert!(ThisComputer.is_here(std::net::SocketAddrV6::new("fe80::1".parse().unwrap(), peer.port(), 0, 1).into()));
    // What the system itself says, for a program that Eva does not find by herself.
    #[cfg(target_os = "macos")]
    assert_eq!(ThisComputer.unseen(peer, hers), Unseen::By(vec![me]));
    #[cfg(target_os = "macos")]
    assert_eq!(ThisComputer.unseen(peer, hers.wrapping_add(1)), Unseen::Hidden);
    #[cfg(target_os = "linux")]
    if let Some(group) = super::computer::linux::group(peer, hers) {
        assert_eq!(Some(group), super::computer::linux::unit(me));
    }
    drop(ours);
    let closed = (0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        ThisComputer.her_ends(peer, hers) == [false]
    });
    assert!(closed && ThisComputer.her_ends(peer, hers.wrapping_add(1)).is_empty(), "Eva sees only her own end");

    #[cfg(unix)]
    assert_eq!(ThisComputer.parent(me), Some(std::os::unix::process::parent_id()));
    assert_eq!(ThisComputer.parent(0x7fff_fff0), None);
    let words = ThisComputer.words(me);
    assert!(words.first().is_some_and(|program| program.contains("eva")), "{words:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn the_mac_names_the_program_of_a_connection() {
    let text = "                    state\nlaunchd.1\n   tcp4 *:22<->*:*      Listen\nMy Browser 2.0.812\n   tcp4 127.0.0.1:50001<->127.0.0.1:4310     Established\n\
        tunnel.70\n   tcp6 ::1.50002<->::1.4310       Established\n   tcp6 fe80::1%en0.50004<->fe80::1%en0.4310       Established\neva-d.100\n   tcp4 127.0.0.1:4310<->127.0.0.1:50001     Established\n";
    let by = |text: &str, its: &str| super::computer::mac::named_in(text, its.parse().unwrap(), 4310);
    assert_eq!((by(text, "127.0.0.1:50001"), by(text, "[::1]:50002"), by(text, "[fe80::1]:50004")), (Some(vec![812]), Some(vec![70]), Some(vec![70])));
    assert_eq!((by(text, "127.0.0.1:50003"), by(text, "192.0.2.10:50001")), (Some(vec![]), Some(vec![])));
    // The name of a program can look like a connection, or hold a whole line.
    let agents = "   tcp4 127.0.0.1:50005<->127.0.0.1:4310     Established\n";
    assert_eq!(by(&format!("{text}a<->b.900\n{agents}"), "127.0.0.1:50005"), Some(vec![900]));
    assert_eq!(by(&format!("{text}   tcp4 x.900\n{agents}"), "127.0.0.1:50005"), None);
    assert_eq!(by(&format!("{text}x\ny.900\n{agents}"), "127.0.0.1:50005"), None);
}

/// A real program with such a name. Eva has to find it, and not the one that stands above it.
#[cfg(target_os = "macos")]
#[test]
fn the_name_of_a_program_does_not_mislead_the_mac() {
    let folder = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let hers = listener.local_addr().unwrap().port();
    // A copy of these tests. macOS does not start a copy of one of its own programs.
    let program = folder.path().join("a<->b");
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let mut child = std::process::Command::new(&program)
        .args(["--ignored", "--exact", "caller::tests::holds_a_connection_for_the_test_above"])
        .env("EVA_TEST_CONNECT_TO", hers.to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    listener.set_nonblocking(true).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let (_kept, peer) = loop {
        match listener.accept() {
            Ok(connection) => break connection,
            Err(why) if why.kind() == std::io::ErrorKind::WouldBlock && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(20)),
            Err(why) => {
                let _ = child.kill();
                panic!("the program did not connect: {why}");
            }
        }
    };
    let found = (ThisComputer.behind(peer, hers), ThisComputer.unseen(peer, hers));
    let _ = (child.kill(), child.wait());
    assert_eq!(found, (vec![child.id()], Unseen::By(vec![child.id()])));
}

/// Not a test: the program that `the_name_of_a_program_does_not_mislead_the_mac` starts.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "started by another test"]
fn holds_a_connection_for_the_test_above() {
    let Some(port) = std::env::var("EVA_TEST_CONNECT_TO").ok().and_then(|port| port.parse::<u16>().ok()) else { return };
    let _kept = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    // Until the other test ends it, or ends itself.
    let _ = std::io::Read::read(&mut std::io::stdin(), &mut [0u8]);
}

/// launchd gives a job and all that comes from it one number, also what cut itself loose.
#[cfg(target_os = "macos")]
#[test]
fn the_mac_keeps_a_job_together() {
    use super::computer::mac::*;
    let me = job(std::process::id()).unwrap();
    let out = std::process::Command::new("perl")
        .args(["-MPOSIX", "-e", "if (fork) { exit } POSIX::setsid(); if (fork) { exit } close STDOUT; open(F, '>&', STDERR); print F $$; close F; close STDERR; sleep 20"])
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    let loose: u32 = String::from_utf8_lossy(&out.stderr).trim().parse().unwrap();
    // The one between them may need a moment to end.
    let its_parent = (0..100).map(|_| parent(loose)).find(|one| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        *one == Some(1)
    });
    let its = job(loose);
    let _ = std::process::Command::new("kill").arg(loose.to_string()).status();
    assert_eq!((its, its_parent), (Some(me), Some(Some(1))));
    assert!(is_service_name("dev.eva.daemon") && !is_service_name("0") && !is_service_name("") && !is_service_name("application.com.example.terminal.1.2"));
}

/// The newer kind of address has a table of its own.
#[cfg(windows)]
#[test]
fn windows_names_the_program_behind_the_newer_kind_of_address() {
    let listener = std::net::TcpListener::bind("[::1]:0").unwrap();
    let hers = listener.local_addr().unwrap().port();
    let _caller = std::net::TcpStream::connect(("::1", hers)).unwrap();
    let (_her_end, peer) = listener.accept().unwrap();
    assert_eq!((ThisComputer.behind(peer, hers), ThisComputer.her_ends(peer, hers)), (vec![std::process::id()], vec![true]));
}

/// Windows keeps all that comes from Eva together, also when the program between them has ended. It
/// never says that another program took its place, not even when a newer one has its number.
#[cfg(windows)]
#[test]
fn windows_keeps_together_what_came_from_eva() {
    use super::computer::windows::*;
    use std::process::{Command, Stdio};
    keep_together().unwrap();
    let me = std::process::id();
    // It starts another one that stays, says its number and ends.
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", "(Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList '-NoProfile','-Command','Start-Sleep 60').Id; $PID"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    let numbers: Vec<u32> = said.split_whitespace().map(|one| one.parse().unwrap()).collect();
    let [loose, between] = numbers[..] else { panic!("{said}") };
    // Eva may use a look that another test took a moment ago.
    std::thread::sleep(std::time::Duration::from_millis(100));
    let found = (parent(loose), parent(between), came_from_her(loose), who(&ThisComputer, me, &[], loose, false), who(&ThisComputer, me, &[loose], loose, false));
    let mut child = Command::new("powershell").args(["-NoProfile", "-Command", "Start-Sleep 60"]).spawn().unwrap();
    let its = (parent(child.id()), came_from_her(child.id()));
    let _ = (child.kill(), child.wait());
    let _ = Command::new("taskkill").args(["/F", "/PID", &loose.to_string()]).stdout(Stdio::null()).status();
    assert_eq!(found, (Some(0), None, true, Caller::Agent, PERSON));
    assert_eq!(its, (Some(me), true));
    // What started this test does not come from it, and neither do the programs of Windows.
    let above = parent(me).unwrap();
    assert!(above > 0 && !came_from_her(above) && !came_from_her(4));

    assert!(was_there(5, 5, 9) && was_there(4, 5, 9) && !was_there(6, 5, 9));
    assert!(was_there(12, 5, 9), "somebody set the clock back");
}

#[test]
fn pairing_details_are_protected_for_both_messaging_and_phone() {
    for path in ["/api/local/channels", "/api/local/phone/pair"] {
        for method in [Method::GET, Method::HEAD, Method::OPTIONS, Method::POST, Method::DELETE] {
            assert!(!is_for_agents(&method, path), "{method} {path}");
        }
    }
}

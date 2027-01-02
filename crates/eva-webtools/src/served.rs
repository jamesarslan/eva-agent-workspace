//! Which web servers on this computer were started by a command of this run.

/// Whether every server that listens at this port was started by a command of this run. The same
/// port can belong to several, one for each address of this computer, and a browser picks one. So a
/// single other one is enough for a no, and so is one whose program nobody may look at.
pub fn by_this_run(port: u16) -> bool {
    by_mark(port, eva_harness::run_mark())
}

/// The daemon has many active sessions. A process-wide mark alone cannot
/// identify a server started by a particular Work session.
pub fn by_mark(port: u16, expected: &str) -> bool {
    !expected.is_empty() && listeners(port).is_some_and(|all| !all.is_empty() && all.iter().all(|holders| !holders.is_empty() && holders.iter().all(|pid| is_marked(*pid, expected))))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn is_marked(pid: u32, expected: &str) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let pid = Pid::from_u32(pid);
    let mark = format!("{}={}", eva_harness::RUN_MARK, expected);
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_environ(UpdateKind::Always));
    system.process(pid).is_some_and(|program| program.environ().iter().any(|entry| entry.to_str() == Some(mark.as_str())))
}

/// For each open door at this port, the programs that hold it. `None` when this cannot be told.
#[cfg(target_os = "linux")]
fn listeners(port: u16) -> Option<Vec<Vec<u32>>> {
    let mut tables = std::fs::read_to_string("/proc/net/tcp").ok()?;
    // A computer without the newer kind of address has no such table.
    tables.push_str(&std::fs::read_to_string("/proc/net/tcp6").unwrap_or_default());
    let sockets = sockets_in(&tables, port);
    if sockets.is_empty() {
        return Some(Vec::new());
    }
    let mut holders = vec![Vec::new(); sockets.len()];
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else { continue };
        // The programs of others keep this closed. Then their doors stay without a holder here.
        let Ok(open) = std::fs::read_dir(entry.path().join("fd")) else { continue };
        for link in open.flatten().filter_map(|open| std::fs::read_link(open.path()).ok()) {
            if let Some(at) = sockets.iter().position(|socket| link.to_str() == Some(socket)) {
                holders[at].push(pid);
            }
        }
    }
    Some(holders)
}

#[cfg(any(target_os = "linux", test))]
fn sockets_in(tables: &str, port: u16) -> Vec<String> {
    let row = |line: &str| {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let own = u16::from_str_radix(parts.get(1)?.rsplit_once(':')?.1, 16).ok()?;
        (own == port && parts.get(3) == Some(&"0A")).then(|| parts.get(9).map(|socket| format!("socket:[{socket}]"))).flatten()
    };
    tables.lines().filter_map(row).collect()
}

/// The programs that listen here, and for each address of this computer the one that answers. The
/// system does not list the programs of other people, and hides from Eva that something is missing.
/// So she calls the port and looks who holds the other end: when she cannot see it, she asks.
#[cfg(target_os = "macos")]
fn listeners(port: u16) -> Option<Vec<Vec<u32>>> {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
    use std::time::Duration;
    let listed = |state: &str, what: &str| {
        let args = ["-nP", &format!("-iTCP:{port}"), state, what];
        let out = std::process::Command::new("/usr/sbin/lsof").args(args).env("LC_ALL", "C").stdin(std::process::Stdio::null()).output().ok()?;
        String::from_utf8(out.stdout).ok()
    };
    let mut doors = held_in(&listed("-sTCP:LISTEN", "-Fpd")?, 'd');
    for address in [SocketAddr::from((Ipv4Addr::LOCALHOST, port)), SocketAddr::from((Ipv6Addr::LOCALHOST, port))] {
        let call = match TcpStream::connect_timeout(&address, Duration::from_millis(500)) {
            Ok(call) => call,
            Err(why) if why.kind() == std::io::ErrorKind::ConnectionRefused => continue,
            Err(_) => return None,
        };
        let end = format!("{address}->{}", call.local_addr().ok()?);
        let mut answers = Vec::new();
        // A server takes a call a moment after it came.
        for _ in 0..5 {
            answers = held_in(&listed("-sTCP:ESTABLISHED", "-Fpn")?, 'n').remove(&end).unwrap_or_default();
            if !answers.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        doors.insert(end, answers);
    }
    Some(doors.into_values().collect())
}

/// Who holds what, from the lines of `lsof -F`: `p` a program, `field` the thing that it holds.
#[cfg(any(target_os = "macos", test))]
fn held_in(text: &str, field: char) -> std::collections::BTreeMap<String, Vec<u32>> {
    let mut held = std::collections::BTreeMap::<String, Vec<u32>>::new();
    let mut pid = None;
    for line in text.lines() {
        if let Some(number) = line.strip_prefix('p') {
            pid = number.parse().ok();
        } else if let (Some(thing), Some(pid)) = (line.strip_prefix(field), pid) {
            held.entry(thing.to_string()).or_default().push(pid);
        }
    }
    held
}

// Eva cannot tell here who listens, so she asks.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn listeners(_port: u16) -> Option<Vec<Vec<u32>>> {
    None
}
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn is_marked(_pid: u32, _expected: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_doors_of_a_port_are_found_in_what_the_system_says() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4711 1\n   1: 0100007F:1F90 0100007F:C001 01 00000000:00000000 00:00000000 00000000  1000        0 4712 1\n   2: 00000000000000000000000001000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4713 1\n   3: 0100007F:1F91 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4714 1\n";
        assert_eq!(sockets_in(table, 8080), ["socket:[4711]", "socket:[4713]"]);
        assert!(sockets_in(table, 80).is_empty());

        // Two programs can hold one door, and one program two.
        let of = |text: &str, field| held_in(text, field).into_iter().collect::<Vec<_>>();
        assert_eq!(of("p10\nf3\nd0xa\nf4\nd0xb\np11\nf3\nd0xa\n", 'd'), [("0xa".to_string(), vec![10, 11]), ("0xb".to_string(), vec![10])]);
        assert_eq!(of("p10\nf5\nn127.0.0.1:8080->127.0.0.1:50001\np12\nf9\nn127.0.0.1:50001->127.0.0.1:8080\n", 'n')[1], ("127.0.0.1:8080->127.0.0.1:50001".to_string(), vec![10]));
    }

    /// A server that a command left running belongs to the run, one of another program does not,
    /// and a port with both of them does not either.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn only_what_a_command_of_this_run_serves_counts() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};
        // This program itself was started by no command of this run.
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = other.local_addr().unwrap().port();
        assert!(!by_this_run(taken));

        // The newer kind of address, so that two programs can have the same port.
        // A v6-only ephemeral port may already have an unrelated IPv4 listener. Reserve
        // both families before reporting readiness. The guard never listens. The shared
        // port case intentionally keeps the other program's IPv4 listener instead.
        let serve = r#"import errno, socket, sys
port = int(sys.argv[1])
for _ in range(64):
    s = socket.socket(socket.AF_INET6)
    s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
    s.bind(('::1', port))
    if port:
        break
    guard = socket.socket(socket.AF_INET)
    try:
        guard.bind(('', s.getsockname()[1]))
        # macOS probes both loopback addresses. A bound but idle socket stalls that probe.
        if sys.platform == 'darwin':
            guard.close()
        break
    except OSError as error:
        if error.errno != errno.EADDRINUSE:
            raise
        guard.close()
        s.close()
else:
    print('no free port', flush=True)
    sys.exit(1)
s.listen()
print(s.getsockname()[1], flush=True)
held = [s.accept() for _ in range(99)]
"#;
        let start = |port: u16, mark: &str| {
            let started = Command::new("python3").args(["-c", serve, &port.to_string()]).env(eva_harness::RUN_MARK, mark).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
            let mut program = started.ok()?;
            let mut line = String::new();
            BufReader::new(program.stdout.take()?).read_line(&mut line).ok()?;
            if line.is_empty() {
                let _ = program.wait();
                return None;
            }
            Some((line.trim().parse::<u16>().expect("a free test port"), program))
        };
        for (port, mark, counts) in [(0, eva_harness::run_mark(), true), (0, "another-run", false), (taken, eva_harness::run_mark(), false)] {
            // Without Python, or without that kind of address, there is nothing to look at.
            let Some((port, mut program)) = start(port, mark) else { return };
            let counted = by_this_run(port);
            let session = by_mark(port, "another-run");
            let _ = program.kill();
            let _ = program.wait();
            assert_eq!(counted, counts, "{mark}");
            assert_eq!(session, mark == "another-run");
        }
    }
}

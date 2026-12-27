//! The programs of this computer. Reading them needs no more rights than the person has.
use std::io::ErrorKind;
#[cfg(any(not(windows), test))]
use std::net::IpAddr;
use std::net::{SocketAddr, UdpSocket};

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use super::{Programs, Unseen};

pub(super) struct ThisComputer;

/// Whether Eva can find the program behind a network connection here.
pub(super) const CAN_LOOK: bool = cfg!(any(target_os = "macos", target_os = "linux", windows));

/// The same address, however it is written: without the interface, and the older kind as itself.
fn plain(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

fn look<T>(pid: u32, take: impl FnOnce(&sysinfo::Process) -> T) -> Option<T> {
    let pid = Pid::from_u32(pid);
    let what = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always).with_environ(UpdateKind::Always);
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, what);
    system.process(pid).map(take)
}

/// Whether this entry of an environment is the mark of what Eva starts, and not the one of a
/// terminal in her page, where a person types.
pub(super) fn marks_an_agent(entry: &str) -> bool {
    entry.split_once('=').is_some_and(|(name, value)| name == eva_worklevel::STARTED_BY_EVA_ENV && !matches!(value, "" | eva_worklevel::A_PERSON_TYPES))
}

impl Programs for ThisComputer {
    fn parent(&self, pid: u32) -> Option<u32> {
        #[cfg(target_os = "macos")]
        return mac::parent(pid);
        #[cfg(target_os = "linux")]
        return linux::parent(pid);
        #[cfg(windows)]
        return windows::parent(pid);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        look(pid, |program| program.parent().map_or(0, Pid::as_u32))
    }

    fn words(&self, pid: u32) -> Vec<String> {
        look(pid, |program| program.cmd().iter().map(|word| word.to_string_lossy().into_owned()).collect()).unwrap_or_default()
    }

    fn is_marked(&self, pid: u32) -> bool {
        look(pid, |program| program.environ().iter().filter_map(|entry| entry.to_str()).any(marks_an_agent)).unwrap_or(false)
    }

    /// Elsewhere the computer keeps the variables that a program was started with. On Windows they are
    /// what the program made of them, and `eva` marks herself for what she starts. She looks at the
    /// mark that she found before she asks.
    fn its_own_mark_counts(&self) -> bool {
        !cfg!(windows)
    }

    fn is_in_her_service(&self, pid: u32) -> bool {
        // Only what came from this Eva is in there, also when another one started her.
        #[cfg(windows)]
        return windows::came_from_her(pid);
        #[cfg(not(windows))]
        if !super::is_first() {
            return false;
        }
        #[cfg(target_os = "macos")]
        return mac::is_a_service() && mac::job(pid).is_some_and(|job| mac::job(std::process::id()) == Some(job));
        #[cfg(target_os = "linux")]
        return linux::unit(std::process::id()).is_some_and(|mine| linux::is_hers(&mine) && linux::unit(pid).is_some_and(|its| linux::is_within(&its, &mine)));
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = pid;
            false
        }
    }

    fn is_here(&self, mut peer: SocketAddr) -> bool {
        // A program can only listen on an address that its computer has. Any other problem says
        // nothing, and then the address counts as one of this computer.
        peer.set_port(0);
        if peer.ip().to_canonical().is_ipv4() {
            peer.set_ip(peer.ip().to_canonical());
        }
        peer.ip().is_loopback() || !UdpSocket::bind(peer).is_err_and(|why| why.kind() == ErrorKind::AddrNotAvailable)
    }

    fn unseen(&self, peer: SocketAddr, port: u16) -> Unseen {
        #[cfg(target_os = "macos")]
        return mac::unseen(plain(peer), port);
        #[cfg(target_os = "linux")]
        return linux::unseen(plain(peer), port);
        // Windows names the program of every connection, or there is none.
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (peer, port);
            Unseen::Hidden
        }
    }

    fn behind(&self, peer: SocketAddr, port: u16) -> Vec<u32> {
        #[cfg(target_os = "macos")]
        return mac::behind(plain(peer), port);
        #[cfg(target_os = "linux")]
        return linux::behind(plain(peer), port);
        #[cfg(windows)]
        return windows::behind(plain(peer), port);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = (peer, port);
            Vec::new()
        }
    }

    fn her_ends(&self, peer: SocketAddr, port: u16) -> Vec<bool> {
        #[cfg(target_os = "macos")]
        return mac::her_ends(plain(peer), port);
        #[cfg(target_os = "linux")]
        return linux::her_ends(plain(peer), port);
        #[cfg(windows)]
        return windows::her_ends(plain(peer), port);
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        {
            let _ = (peer, port);
            Vec::new()
        }
    }
}

#[cfg(windows)]
pub(super) mod windows;

#[cfg(target_os = "macos")]
pub(super) mod mac {
    //! What `<sys/proc_info.h>` offers. The offsets are those of its structures.
    use super::{plain, IpAddr, SocketAddr, Unseen};
    use libc::{c_int, c_void};
    use std::net::Ipv6Addr;

    const SHORT_INFO: c_int = 13;
    const JOB_INFO: c_int = 20;
    const SOCKET_INFO: c_int = 3;
    const A_SOCKET: u32 = 2;
    const TCP: u32 = 2;
    const ESTABLISHED: u32 = 4;

    fn number(from: &[u8], at: usize) -> u32 {
        from.get(at..at + 4).and_then(|four| four.try_into().ok()).map_or(0, u32::from_ne_bytes)
    }

    fn told<const N: usize>(pid: u32, what: c_int) -> Option<[u8; N]> {
        let mut answer = [0u8; N];
        let size = c_int::try_from(N).ok()?;
        // SAFETY: the system writes at most `size` bytes into `answer`, which has that length.
        let got = unsafe { libc::proc_pidinfo(c_int::try_from(pid).ok()?, what, 0, answer.as_mut_ptr().cast::<c_void>(), size) };
        (got == size).then_some(answer)
    }

    /// `proc_bsdshortinfo`: its number, then its parent's. It also answers for other accounts.
    pub fn parent(pid: u32) -> Option<u32> {
        told::<64>(pid, SHORT_INFO).map(|info| number(&info, 4))
    }

    /// The number that launchd gives a job and everything that comes from it.
    pub fn job(pid: u32) -> Option<u64> {
        let info = told::<40>(pid, JOB_INFO)?;
        info[..8].try_into().ok().map(u64::from_ne_bytes).filter(|job| *job != 0)
    }

    /// launchd names a job in its environment. An app and a terminal have another name there.
    pub fn is_a_service() -> bool {
        std::env::var("XPC_SERVICE_NAME").is_ok_and(|name| is_service_name(&name))
    }

    pub fn is_service_name(name: &str) -> bool {
        !name.is_empty() && name != "0" && !name.starts_with("application.")
    }

    fn all() -> Vec<u32> {
        let mut pids = vec![0 as c_int; 16 * 1024];
        let size = c_int::try_from(std::mem::size_of_val(pids.as_slice())).unwrap_or(0);
        // SAFETY: the system writes at most `size` bytes into `pids`, which has that length.
        let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast::<c_void>(), size) };
        pids.truncate(usize::try_from(got).unwrap_or(0));
        pids.into_iter().filter_map(|pid| u32::try_from(pid).ok()).collect()
    }

    /// The numbers of the sockets that a program has open.
    fn sockets(pid: u32, room: &mut [u8]) -> Vec<c_int> {
        let (Ok(pid), Ok(size)) = (c_int::try_from(pid), c_int::try_from(room.len())) else { return Vec::new() };
        // SAFETY: the system writes at most `size` bytes into `room`, which has that length.
        let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, room.as_mut_ptr().cast::<c_void>(), size) };
        let list = room.get(..usize::try_from(got).unwrap_or(0)).unwrap_or_default();
        list.chunks_exact(8).filter(|one| number(one, 4) == A_SOCKET).filter_map(|one| c_int::try_from(number(one, 0)).ok()).collect()
    }

    /// A connection as one of its two programs sees it, and whether the other end still holds on.
    struct End {
        own: SocketAddr,
        other: SocketAddr,
        open: bool,
    }

    /// From `socket_fdinfo`.
    fn connection(pid: u32, socket: c_int) -> Option<End> {
        let mut info = [0u8; 792];
        let size = c_int::try_from(info.len()).ok()?;
        // SAFETY: the system writes at most `size` bytes into `info`, which has that length.
        let got = unsafe { libc::proc_pidfdinfo(c_int::try_from(pid).ok()?, socket, SOCKET_INFO, info.as_mut_ptr().cast::<c_void>(), size) };
        let address = |at: usize, port: usize| {
            let mut sixteen: [u8; 16] = info[at..at + 16].try_into().unwrap_or_default();
            let ip = match info[288] & 1 {
                // The older kind stands in the last four.
                1 => IpAddr::from([sixteen[12], sixteen[13], sixteen[14], sixteen[15]]),
                _ => {
                    // The system keeps the interface inside an address of a single network.
                    if Ipv6Addr::from(sixteen).is_unicast_link_local() {
                        (sixteen[2], sixteen[3]) = (0, 0);
                    }
                    IpAddr::from(sixteen)
                }
            };
            plain(SocketAddr::new(ip, u16::from_be_bytes([info[port], info[port + 1]])))
        };
        (got == size && number(&info, 256) == TCP).then(|| End { own: address(312, 268), other: address(296, 264), open: number(&info, 344) == ESTABLISHED })
    }

    pub fn behind(peer: SocketAddr, hers: u16) -> Vec<u32> {
        let mut room = vec![0u8; 8 * 16 * 1024];
        let holds = |pid, socket| connection(pid, socket).is_some_and(|end| end.own == peer && end.other.port() == hers);
        all().into_iter().filter(|pid| sockets(*pid, &mut room).into_iter().any(|socket| holds(*pid, socket))).collect()
    }

    pub fn her_ends(peer: SocketAddr, hers: u16) -> Vec<bool> {
        let me = std::process::id();
        let mut room = vec![0u8; 8 * 16 * 1024];
        let ends = sockets(me, &mut room).into_iter().filter_map(|socket| connection(me, socket));
        ends.filter(|end| end.own.port() == hers && end.other == peer).map(|end| end.open).collect()
    }

    /// The system's own tool also names a program that hides its connection, that has more open
    /// than Eva reads, or that belongs to another account. The name of a program may hold anything,
    /// also a made-up connection, so Eva asks once more about each program alone.
    pub fn unseen(peer: SocketAddr, hers: u16) -> Unseen {
        let ask = |only: &[&str]| {
            let tool = [&["/usr/bin/nettop", "-m", "tcp", "-l", "1", "-n", "-x", "-J", "state"], only].concat();
            eva_doctor::env::run_command(&tool, std::time::Duration::from_secs(5)).1
        };
        let mut all = named_in(&ask(&[]), peer, hers).unwrap_or_default();
        all.retain(|pid| named_in(&ask(&["-p", &pid.to_string()]), peer, hers).is_some_and(|named| named == [*pid]));
        match all.is_empty() {
            true => Unseen::Hidden,
            false => Unseen::By(all),
        }
    }

    /// `curl.4321` in a line of its own, and below it `   tcp4 127.0.0.1:50001<->127.0.0.1:4310`. In
    /// the newer kind of address a dot stands before the port. `None` when a line is neither.
    pub fn named_in(text: &str, peer: SocketAddr, hers: u16) -> Option<Vec<u32>> {
        let mut program = None;
        let mut all = Vec::new();
        for line in text.lines().filter(|line| !matches!(line.trim(), "" | "state")) {
            let row = [("   tcp4 ", ':'), ("   tcp6 ", '.')].into_iter().find_map(|(begin, dot)| Some((line.strip_prefix(begin)?, dot)));
            if let Some((row, dot)) = row {
                let (own, other) = row.split_whitespace().next()?.split_once("<->")?;
                let own = own.rsplit_once(dot).and_then(|(address, port)| {
                    let address = address.split('%').next()?.parse().ok()?;
                    Some(plain(SocketAddr::new(address, port.parse().ok()?)))
                });
                if own == Some(peer) && other.rsplit(dot).next().and_then(|port| port.parse().ok()) == Some(hers) {
                    all.push(program?);
                }
            } else {
                program = Some(line.trim_end().rsplit_once('.')?.1.parse::<u32>().ok()?);
            }
        }
        Some(all)
    }
}

#[cfg(any(target_os = "linux", test))]
pub(super) mod linux {
    //! What Linux writes in `/proc`.
    use super::{plain, IpAddr, SocketAddr};

    /// The unit of systemd that a program belongs to, from its `cgroup` file.
    pub fn unit_in(text: &str) -> Option<String> {
        let line = text.lines().find(|line| line.starts_with("0::")).or_else(|| text.lines().find(|line| line.contains(":name=systemd:")))?;
        line.splitn(3, ':').nth(2).map(str::to_string)
    }

    /// Whether this is the unit that `eva setup` made for Eva, and nothing that she shares.
    pub fn is_hers(unit: &str) -> bool {
        unit.rsplit('/').next().is_some_and(|name| name.starts_with("eva-d") && name.ends_with(".service"))
    }

    pub fn is_within(unit: &str, hers: &str) -> bool {
        unit.strip_prefix(hers).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// `0100007F:C001`: groups of four bytes, each one as a number of this computer, and the port.
    fn address(text: &str) -> Option<SocketAddr> {
        let (ip, port) = text.split_once(':')?;
        let groups = ip.as_bytes().chunks(8).map(|group| u32::from_str_radix(std::str::from_utf8(group).ok()?, 16).ok());
        let bytes: Vec<u8> = groups.collect::<Option<Vec<u32>>>()?.into_iter().flat_map(u32::to_ne_bytes).collect();
        let ip = <[u8; 4]>::try_from(bytes.as_slice()).map(IpAddr::from).or_else(|_| <[u8; 16]>::try_from(bytes.as_slice()).map(IpAddr::from)).ok()?;
        Some(plain(SocketAddr::new(ip, u16::from_str_radix(port, 16).ok()?)))
    }

    /// The lines of a table for the connection between this address and Eva's port, as the other
    /// program has it, or as Eva has it.
    fn lines<'a>(table: &'a str, peer: SocketAddr, hers: u16, as_eva: bool) -> impl Iterator<Item = Vec<&'a str>> + 'a {
        table.lines().skip(1).map(|line| line.split_whitespace().collect::<Vec<_>>()).filter(move |parts| {
            let at = |place: usize| parts.get(place).and_then(|text| address(text));
            let (its, eva) = if as_eva { (at(2), at(1)) } else { (at(1), at(2)) };
            its == Some(peer) && eva.is_some_and(|eva| eva.port() == hers)
        })
    }

    /// The program that started this one, from its `stat` file. A name may hold anything.
    pub fn parent_in(stat: &str) -> Option<u32> {
        stat.rsplit(") ").next()?.split(' ').nth(1)?.parse().ok()
    }

    /// The number of the account that a program works for, from its `status` file.
    pub fn account_of(status: &str) -> Option<u32> {
        status.lines().find_map(|line| line.strip_prefix("Uid:"))?.split_whitespace().next()?.parse().ok()
    }

    /// Whose open connection this is: the number of the account. Once it is being closed, Linux
    /// writes 0 there.
    pub fn account_in(table: &str, peer: SocketAddr, hers: u16) -> Option<u32> {
        lines(table, peer, hers, false).find(|parts| parts.get(3) == Some(&"01"))?.get(7)?.parse().ok()
    }

    /// Whether an account is one that a person may give to programs of their own, as containers do.
    /// `/etc/subuid` has a line `name:first:how many` for each person.
    pub fn is_lent(subuid: &str, account: u32) -> bool {
        subuid.lines().any(|line| {
            let mut parts = line.split(':').skip(1).map(|part| part.trim().parse::<u32>().ok());
            matches!((parts.next().flatten(), parts.next().flatten()), (Some(first), Some(many)) if account >= first && account - first < many)
        })
    }

    /// The sockets of a connection, from `/proc/net/tcp` or `tcp6`.
    pub fn sockets_in(table: &str, peer: SocketAddr, hers: u16) -> Vec<String> {
        lines(table, peer, hers, false).filter_map(|parts| parts.get(9).filter(|inode| **inode != "0").map(|inode| format!("socket:[{inode}]"))).collect()
    }

    /// Eva's own ends in one of these tables, and whether the other end still holds on.
    pub fn her_ends_in(table: &str, peer: SocketAddr, hers: u16) -> Vec<bool> {
        lines(table, peer, hers, true).map(|parts| parts.get(3) == Some(&"01")).collect()
    }

    #[cfg(target_os = "linux")]
    fn tables() -> impl Iterator<Item = String> {
        ["/proc/net/tcp", "/proc/net/tcp6"].into_iter().filter_map(|file| std::fs::read_to_string(file).ok())
    }

    #[cfg(target_os = "linux")]
    pub fn her_ends(peer: SocketAddr, hers: u16) -> Vec<bool> {
        tables().flat_map(|table| her_ends_in(&table, peer, hers)).collect()
    }

    #[cfg(target_os = "linux")]
    pub fn parent(pid: u32) -> Option<u32> {
        parent_in(&std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
    }

    /// The group of programs in which a connection was opened, from what `ss` prints:
    /// `ESTAB 0 0 127.0.0.1:50001 127.0.0.1:4310 cgroup:/user.slice/…/session-3.scope`.
    /// `/` is all programs, so it says nothing.
    pub fn group_in(text: &str, peer: SocketAddr, hers: u16) -> Option<String> {
        text.lines().find_map(|line| {
            let mut parts = line.split_whitespace().skip(3);
            let (address, port) = parts.next()?.rsplit_once(':')?;
            let ip = address.split('%').next()?.trim_matches(['[', ']']).parse().ok()?;
            if plain(SocketAddr::new(ip, port.parse().ok()?)) != peer || parts.next()?.rsplit(':').next()?.parse() != Ok(hers) {
                return None;
            }
            parts.find_map(|part| part.strip_prefix("cgroup:")).filter(|group| group.starts_with('/') && group.len() > 1).map(str::to_string)
        })
    }

    /// Whether a program could be the one that opened a connection and does not show it. Eva's own
    /// group holds her agents, and an agent's program can hide a connection from her however she
    /// looks, so there it is every program. A login over SSH, for example, has a group of its own.
    /// There it is only one that does not show what it has open. Without a group nothing is ruled out.
    pub fn could_be(group: Option<&str>, eva: Option<&str>, its: Option<&str>, shows: bool) -> bool {
        match group {
            None => true,
            Some(group) => its == Some(group) && (!shows || eva.is_none_or(|eva| is_within(group, eva))),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn group(peer: SocketAddr, hers: u16) -> Option<String> {
        let tool = ["/usr/bin/ss", "/usr/sbin/ss", "/bin/ss", "/sbin/ss"].into_iter().find(|tool| std::path::Path::new(tool).exists())?;
        let (_, text) = eva_doctor::env::run_command(&[tool, "-Htn", "--cgroup", &format!("dport = :{hers}")], std::time::Duration::from_secs(5));
        group_in(&text, peer, hers)
    }

    /// Linux names the account of every connection. In Eva's own account, or in one that is lent to
    /// it, these are the programs that it could be.
    #[cfg(target_os = "linux")]
    pub fn unseen(peer: SocketAddr, hers: u16) -> super::Unseen {
        use super::Unseen;
        // SAFETY: it reads a number and cannot fail.
        let mine = unsafe { libc::getuid() };
        let Some(account) = tables().find_map(|table| account_in(&table, peer, hers)) else { return Unseen::Hidden };
        if account != mine && !is_lent(&std::fs::read_to_string("/etc/subuid").unwrap_or_default(), account) {
            return Unseen::OfAnotherAccount;
        }
        let me = std::process::id();
        let (group, eva) = (group(peer, hers), unit(me));
        let could = |pid: &u32| {
            let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
            let shows = || std::fs::read_dir(format!("/proc/{pid}/fd")).is_ok();
            *pid != me && account_of(&status) == Some(account) && could_be(group.as_deref(), eva.as_deref(), unit(*pid).as_deref(), shows())
        };
        let Ok(all) = std::fs::read_dir("/proc") else { return Unseen::Hidden };
        match all.flatten().filter_map(|one| one.file_name().to_str()?.parse().ok()).filter(could).collect::<Vec<u32>>() {
            all if all.is_empty() => Unseen::Hidden,
            all => Unseen::By(all),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn unit(pid: u32) -> Option<String> {
        unit_in(&std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?)
    }

    #[cfg(target_os = "linux")]
    pub fn behind(peer: SocketAddr, hers: u16) -> Vec<u32> {
        let sockets: Vec<String> = tables().flat_map(|table| sockets_in(&table, peer, hers)).collect();
        if sockets.is_empty() {
            return Vec::new();
        }
        let holds = |pid: &u32| {
            let Ok(open) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
            open.flatten().filter_map(|one| std::fs::read_link(one.path()).ok()).any(|link| link.to_str().is_some_and(|link| sockets.iter().any(|one| one == link)))
        };
        let Ok(all) = std::fs::read_dir("/proc") else { return Vec::new() };
        all.flatten().filter_map(|one| one.file_name().to_str()?.parse().ok()).filter(holds).collect()
    }
}

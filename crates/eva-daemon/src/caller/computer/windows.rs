//! What Windows says about its connections and programs. It says it about all of them, also about
//! those of other accounts and those that let nobody look into them.
use super::{plain, SocketAddr};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::NetworkManagement::IpHelper as net;
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
use windows_sys::Win32::System::JobObjects as job;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

/// Room for an answer grows this often before Eva gives up.
const TRIES: usize = 12;

/// Eva herself and all that comes from her.
static HERS: OnceLock<OwnedHandle> = OnceLock::new();

/// Put this program into a job of its own, before it starts another one. Windows puts all that a
/// program of a job starts into the same job, through any number of programs, and lets none of them
/// out: the job does not allow it. It has no limits, and it ends nothing when Eva ends.
pub fn keep_together() -> std::io::Result<()> {
    // SAFETY: without a name and without attributes nothing is read, and no other program gets it.
    let new = unsafe { job::CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if new.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the handle is new and nobody else closes it.
    let new = unsafe { OwnedHandle::from_raw_handle(new) };
    // SAFETY: both handles are open during the call.
    if unsafe { job::AssignProcessToJobObject(new.as_raw_handle(), GetCurrentProcess()) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let _ = HERS.set(new);
    Ok(())
}

/// Whether it came from Eva, also when every program between them has ended.
pub fn came_from_her(pid: u32) -> bool {
    HERS.get().is_some_and(|hers| members(hers).contains(&pid))
}

/// The programs of a job and of the jobs inside it. The program itself is not asked, because it can
/// close itself to others.
fn members(of: &OwnedHandle) -> Vec<u32> {
    // Two counts of four bytes, then a number of the size of a pointer for each program.
    const HEAD: usize = std::mem::offset_of!(job::JOBOBJECT_BASIC_PROCESS_ID_LIST, ProcessIdList) / size_of::<usize>();
    let mut room = vec![0usize; 1024];
    for _ in 0..TRIES {
        let size = u32::try_from(std::mem::size_of_val(room.as_slice())).unwrap_or(0);
        // SAFETY: Windows writes at most `size` bytes into `room`, which has that length.
        let done = unsafe { job::QueryInformationJobObject(of.as_raw_handle(), job::JobObjectBasicProcessIdList, room.as_mut_ptr().cast(), size, std::ptr::null_mut()) };
        if done != 0 {
            // SAFETY: `room` begins with the two counts and is aligned for them.
            let count = unsafe { room.as_ptr().cast::<u32>().add(1).read() } as usize;
            return room[HEAD..].iter().take(count).filter_map(|pid| u32::try_from(*pid).ok()).collect();
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(ERROR_MORE_DATA as i32) {
            break;
        }
        room.resize(room.len() * 2, 0);
    }
    Vec::new()
}

struct Program {
    pid: u32,
    /// Windows keeps this number when that program has ended, and may give it to another one.
    parent: u32,
    began: i64,
}

/// Now, as Windows counts: in steps of 100 nanoseconds since 1601.
fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() / 100;
    i64::try_from(since).unwrap_or(0) + 116_444_736_000_000_000
}

/// Whether a program was there at that time. One that seems to begin in the future is older: somebody
/// set the clock back.
pub fn was_there(began: i64, then: i64, now: i64) -> bool {
    began <= then || began > now
}

/// How long one look at all programs counts. Following a line of programs asks for each of them, and
/// Windows only tells about all at once, which takes several milliseconds.
const FRESH: Duration = Duration::from_millis(20);

static LAST: Mutex<Option<(Instant, Arc<Vec<Program>>)>> = Mutex::new(None);

/// All programs at one moment. A look that does not know the program `with` was too early for it.
fn programs(with: u32) -> Arc<Vec<Program>> {
    let mut last = LAST.lock().unwrap_or_else(|broken| broken.into_inner());
    if let Some((_, all)) = last.as_ref().filter(|(at, all)| at.elapsed() < FRESH && all.iter().any(|one| one.pid == with)) {
        return Arc::clone(all);
    }
    let at = Instant::now();
    let all = Arc::new(look_at_programs());
    *last = Some((at, Arc::clone(&all)));
    all
}

fn look_at_programs() -> Vec<Program> {
    let mut room = vec![0u64; 128 * 1024];
    for _ in 0..TRIES {
        let size = u32::try_from(std::mem::size_of_val(room.as_slice())).unwrap_or(0);
        let mut needs = 0;
        // SAFETY: Windows writes at most `size` bytes into `room`, which has that length.
        match unsafe { NtQuerySystemInformation(SystemProcessInformation, room.as_mut_ptr().cast(), size, &mut needs) } {
            0 => return programs_in(&room),
            STATUS_INFO_LENGTH_MISMATCH => room.resize((needs as usize / 8).max(room.len()) * 5 / 4, 0),
            _ => break,
        }
    }
    Vec::new()
}

fn programs_in(room: &[u64]) -> Vec<Program> {
    let (mut all, mut at) = (Vec::new(), 0);
    while at + size_of::<SYSTEM_PROCESS_INFORMATION>() <= std::mem::size_of_val(room) {
        // SAFETY: a whole entry lies inside `room`, and every pattern of bits is one.
        let one = unsafe { room.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_PROCESS_INFORMATION>().read_unaligned() };
        // Two fields that the header leaves without a name: the time of the start stands behind the
        // private memory, two counts and the cycles, and the parent behind the program's own number.
        let began = one.Reserved1[24..32].try_into().map_or(0, i64::from_ne_bytes);
        all.push(Program { pid: one.UniqueProcessId as usize as u32, parent: one.Reserved2 as usize as u32, began });
        match one.NextEntryOffset {
            0 => break,
            next => at += next as usize,
        }
    }
    all
}

/// The program that started this one, 0 when it has ended.
pub fn parent(pid: u32) -> Option<u32> {
    let all = programs(pid);
    let its = all.iter().find(|one| one.pid == pid)?;
    let now = now();
    Some(all.iter().find(|one| one.pid == its.parent && was_there(one.began, its.began, now)).map_or(0, |one| one.pid))
}

/// A connection as one of its two programs sees it, and whether the other end still holds on.
struct End {
    own: SocketAddr,
    other: SocketAddr,
    open: bool,
    /// The program that opened it, also when it has ended and another one holds it now.
    pid: u32,
    since: i64,
}

/// The rows of one of the two tables, which begin `first` bytes behind its start.
fn rows<R>(kind: u16, first: usize) -> Vec<R> {
    let mut room = vec![0u64; 16 * 1024];
    for _ in 0..TRIES {
        let mut size = u32::try_from(std::mem::size_of_val(room.as_slice())).unwrap_or(0);
        // SAFETY: Windows writes at most `size` bytes into `room`, which has that length.
        match unsafe { net::GetExtendedTcpTable(room.as_mut_ptr().cast(), &mut size, 0, u32::from(kind), net::TCP_TABLE_OWNER_MODULE_ALL, 0) } {
            0 => {
                let from = room.as_ptr().cast::<u8>();
                // SAFETY: every table begins with the number of its rows.
                let count = unsafe { from.cast::<u32>().read() } as usize;
                let fit = (std::mem::size_of_val(room.as_slice()) - first) / size_of::<R>();
                // SAFETY: each of these rows lies inside `room`, and every pattern of bits is one.
                return (0..count.min(fit)).map(|row| unsafe { from.add(first + row * size_of::<R>()).cast::<R>().read_unaligned() }).collect();
            }
            ERROR_INSUFFICIENT_BUFFER => room.resize((size as usize / 8).max(room.len()) * 5 / 4, 0),
            _ => break,
        }
    }
    Vec::new()
}

/// The ends that `wanted` names, among those with the kind of address that `peer` has. The older kind
/// can also stand among the newer one, when a program or Eva uses one socket for both. Each table
/// takes some milliseconds, so the second one is only read when the first one says nothing.
fn ends(peer: SocketAddr, wanted: impl Fn(&End) -> bool) -> Vec<End> {
    let found: Vec<End> = if peer.is_ipv4() { older().into_iter().filter(&wanted).collect() } else { Vec::new() };
    if found.is_empty() { newer().into_iter().filter(wanted).collect() } else { found }
}

/// A port stands in the first two bytes, the higher one first.
fn port(port: u32) -> u16 {
    u16::from_be(port as u16)
}

fn older() -> Vec<End> {
    let address = |ip: u32, at: u32| SocketAddr::new(Ipv4Addr::from(ip.to_ne_bytes()).into(), port(at));
    let rows = rows::<net::MIB_TCPROW_OWNER_MODULE>(AF_INET, std::mem::offset_of!(net::MIB_TCPTABLE_OWNER_MODULE, table));
    rows.into_iter().map(|row| End {
        own: address(row.dwLocalAddr, row.dwLocalPort),
        other: address(row.dwRemoteAddr, row.dwRemotePort),
        open: row.dwState == net::MIB_TCP_STATE_ESTAB as u32,
        pid: row.dwOwningPid,
        since: row.liCreateTimestamp,
    }).collect()
}

fn newer() -> Vec<End> {
    let address = |ip: [u8; 16], at: u32| plain(SocketAddr::new(Ipv6Addr::from(ip).into(), port(at)));
    let rows = rows::<net::MIB_TCP6ROW_OWNER_MODULE>(AF_INET6, std::mem::offset_of!(net::MIB_TCP6TABLE_OWNER_MODULE, table));
    rows.into_iter().map(|row| End {
        own: address(row.ucLocalAddr, row.dwLocalPort),
        other: address(row.ucRemoteAddr, row.dwRemotePort),
        open: row.dwState == net::MIB_TCP_STATE_ESTAB as u32,
        pid: row.dwOwningPid,
        since: row.liCreateTimestamp,
    }).collect()
}

pub fn behind(peer: SocketAddr, hers: u16) -> Vec<u32> {
    let mut found = ends(peer, |end| end.own == peer && end.other.port() == hers && end.pid != 0);
    // The one that opened it may have ended, and a newer program may have its number now.
    let now = now();
    found.retain(|end| programs(end.pid).iter().find(|one| one.pid == end.pid).is_none_or(|one| was_there(one.began, end.since, now)));
    found.into_iter().map(|end| end.pid).collect()
}

pub fn her_ends(peer: SocketAddr, hers: u16) -> Vec<bool> {
    let me = std::process::id();
    ends(peer, |end| end.pid == me && end.own.port() == hers && end.other == peer).into_iter().map(|end| end.open).collect()
}

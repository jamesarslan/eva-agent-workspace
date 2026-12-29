//! Stopping what a command started, and leaving alone what was meant to stay.

use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::command_jobs::Jobs;

/// The commands that run now. In their own process groups they would go on without Eva.
static RUNNING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn running() -> MutexGuard<'static, Vec<u32>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) struct Running(u32);

impl Running {
    pub(super) fn new(pid: u32) -> Self {
        let mut running = running();
        running.push(pid);
        guard::tell("on", pid, &running);
        Self(pid)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = running();
        running.retain(|pid| *pid != self.0);
        guard::tell("off", self.0, &running);
    }
}

/// Whoever ends Eva hard gives her no time to stop her commands, and in sessions of their own they
/// would go on without her. So a small shell waits beside her. When its input ends, she is gone, and
/// it stops what still ran for her. What was meant to stay had ended for her before.
#[cfg(unix)]
mod guard {
    use std::io::Write;
    use std::process::{ChildStdin, Command, Stdio};
    use std::sync::Mutex;

    const WAIT: &str = r#"
groups=' '
while read -r word group; do
    case $word in
        on) groups="$groups$group " ;;
        off) case $groups in *" $group "*) groups="${groups%% "$group" *} ${groups#* "$group" }" ;; esac ;;
    esac
done
for word in TERM KILL; do
    left=
    for group in $groups; do kill -s $word -- "-$group" && left=1; done
    [ "$left" ] || exit 0
    sleep 1
done"#;

    static GUARD: Mutex<Option<ChildStdin>> = Mutex::new(None);

    /// `running` is what runs now, for a guard that has to begin anew.
    pub(super) fn tell(word: &str, group: u32, running: &[u32]) {
        let mut guard = GUARD.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_mut().is_some_and(|guard| writeln!(guard, "{word} {group}").is_ok()) {
            return;
        }
        *guard = if running.is_empty() { None } else { start() };
        if let Some(guard) = guard.as_mut() {
            let all: String = running.iter().map(|group| format!("on {group}\n")).collect();
            let _ = guard.write_all(all.as_bytes());
        }
    }

    fn start() -> Option<ChildStdin> {
        // The project can be writable and may be first on PATH. The guard runs on the host.
        let mut shell = Command::new("/bin/sh");
        shell.env_clear().env("PATH", "/usr/bin:/bin");
        shell.args(["-c", WAIT]).current_dir("/").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        // Whoever ends the group of Eva must not end this one.
        super::super::command::away_from_the_terminal(&mut shell);
        shell.spawn().ok()?.stdin.take()
    }
}

#[cfg(not(unix))]
mod guard {
    pub(super) fn tell(_: &str, _: u32, _: &[u32]) {}
}

/// Stop every command and what it started, because Eva is about to exit.
pub fn stop_running_commands() {
    let commands = running().clone();
    stop_trees(&commands, || {});
}

/// Stop the command and everything it started.
pub(super) fn stop_all(child: &mut Child) {
    stop_trees(&[child.id()], || {
        let _ = child.try_wait();
    });
    let _ = child.kill();
}

/// How long programs may tidy up after they were asked to end. Git takes its lock away then, which
/// would otherwise keep the person out of the repository.
#[cfg(not(windows))]
const TIDY_UP: Duration = Duration::from_secs(1);

/// `look` hears of a command that has ended, or it would still seem to be there.
#[cfg(not(windows))]
fn stop_trees(commands: &[u32], mut look: impl FnMut()) {
    let mut groups = commands.to_vec();
    add_groups_of_children(&mut groups);
    // A group that has ended hears nothing more: another program may have its number by then.
    let tell = |groups: &mut Vec<u32>, word: &str| {
        groups.retain(|id| signal_group(*id, word));
        !groups.is_empty()
    };
    let asked = Instant::now();
    let mut any = tell(&mut groups, "TERM");
    while any && asked.elapsed() < TIDY_UP {
        std::thread::sleep(Duration::from_millis(20));
        look();
        any = tell(&mut groups, "0");
    }
    if any {
        add_groups_of_children(&mut groups);
        tell(&mut groups, "KILL");
    }
}

/// Some programs begin a group of their own, which a signal to the group that started them does
/// not reach.
#[cfg(not(windows))]
fn add_groups_of_children(groups: &mut Vec<u32>) {
    for id in groups.clone() {
        let programs = programs(id);
        let members = programs.iter().filter(|program| program.group == id || program.id == id);
        let tree: Vec<u32> = members.flat_map(|program| tree_of(program.id, &programs)).collect();
        for program in programs.iter().filter(|program| tree.contains(&program.id)) {
            // The sandbox of a Mac does not tell the group. It has the number of whoever began it.
            let group = if program.group > 1 { program.group } else { program.id };
            if !groups.contains(&group) {
                groups.push(group);
            }
        }
    }
}

#[cfg(windows)]
fn stop_trees(commands: &[u32], _: impl FnMut()) {
    commands.iter().for_each(|pid| stop_tree(*pid));
}

#[cfg(windows)]
fn stop_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let mut stop = Command::new("taskkill");
    stop.args(["/T", "/F", "/PID", &pid.to_string()]).creation_flags(super::command::CREATE_NO_WINDOW);
    succeeds(&mut stop);
}

/// How long the program that a shell waits for may take to end when it is asked to.
const INTERRUPT_GRACE: Duration = Duration::from_secs(1);

/// Stop the shell that `call` started and the program it waits for, like Ctrl-C in a terminal.
/// Its `jobs` go on. `false` when nobody can tell which is which; then nothing was asked to end.
///
/// Asking the whole group would not do: a shell tells what it starts with `&` not to listen to
/// that, but some servers, such as Node, listen anyway.
pub(super) fn stop_foreground(child: &mut Child, call: &[&str], jobs: Jobs) -> bool {
    let id = child.id();
    // Or a shell would go on with its line.
    if !cfg!(unix) || !signal(&[id], "STOP") {
        return false;
    }
    let programs = programs(id);
    if !programs.iter().any(|program| program.id == id) {
        return false;
    }
    let is_shell = still_runs(id, call);
    if is_shell {
        let _ = child.kill();
    }
    let (front, is_sure) = waited_for(id, is_shell, jobs, &programs);
    signal(&front, "INT");
    signal(&front, "CONT");
    let asked = Instant::now();
    let mut ended = || match front.first() {
        Some(first) if *first == id => !matches!(child.try_wait(), Ok(None)),
        first => first.is_none_or(|first| !signal(&[*first], "0")),
    };
    while !ended() {
        if asked.elapsed() > INTERRUPT_GRACE {
            return !is_sure || signal(&front, "KILL");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    signal(front.get(1..).unwrap_or_default(), "KILL");
    true
}

/// What the shell with this `id` waits for, and whether that is sure. The last program on a line
/// often takes the place of its shell; then it has the jobs of the shell among its own.
fn waited_for(id: u32, is_shell: bool, jobs: Jobs, programs: &[Program]) -> (Vec<u32>, bool) {
    let started: Vec<&Program> = programs.iter().filter(|program| program.parent == id).collect();
    // The numbers alone would not do: they begin again at the lowest when the highest was given.
    // Where a system tells only the second, that can also happen between two of the same second.
    let highest = |since| started.iter().filter(|program| program.since == since).map(|program| program.id).max();
    let begins_again = |program: &Program| highest(program.since).is_some_and(|id| id - program.id > 50_000);
    let mut started: Vec<_> = started.iter().map(|program| ((program.since, begins_again(program), program.id), *program)).collect();
    started.sort_unstable_by_key(|(order, _)| *order);
    let started: Vec<&Program> = started.into_iter().map(|(_, program)| program).collect();
    // The jobs came first, unless some have ended. A shell waits for what it started last.
    let is_sure = !(is_shell && jobs.waited_for && started.len() <= jobs.own);
    let skipped = if is_shell { jobs.own.min(started.len().saturating_sub(1)) } else { jobs.own };
    let front = started.into_iter().skip(skipped).flat_map(|program| tree_of(program.id, programs));
    ((!is_shell).then_some(id).into_iter().chain(front).collect(), is_sure)
}

/// Whether the program with this `id` is still the one that `call` started.
#[cfg(target_os = "linux")]
fn still_runs(id: u32, call: &[&str]) -> bool {
    let words = std::fs::read(format!("/proc/{id}/cmdline")).unwrap_or_default();
    words.strip_suffix(b"\0").is_some_and(|words| words.split(|byte| *byte == 0).eq(call.iter().map(|word| word.as_bytes())))
}

#[cfg(not(target_os = "linux"))]
fn still_runs(id: u32, call: &[&str]) -> bool {
    let id = id.to_string();
    let mut line = answer("ps", &["-ww", "-o", "args=", "-p", &id]);
    if line.is_empty() {
        // Its own line in the list of its group: the number, then the call.
        let group = answer("pgrep", &["-l", "-f", "-g", &id]);
        line = group.lines().find_map(|line| line.strip_prefix(&format!("{id} "))).unwrap_or_default().to_string();
    }
    // `ps` shows other characters in its own way.
    let call = call.join(" ");
    let start = call.split(|c: char| c != ' ' && !c.is_ascii_graphic()).next().unwrap_or_default();
    line.starts_with(start)
}

/// Whether a command that was stopped left a program of its group running.
pub(super) fn left_running(group: u32) -> bool {
    let is_left = || programs(group).iter().any(|program| program.group == group && !program.ended);
    // One that was just stopped can take a moment to be gone.
    (0..5).all(|_| {
        std::thread::sleep(Duration::from_millis(40));
        is_left()
    })
}

struct Program {
    id: u32,
    parent: u32,
    group: u32,
    /// It ended, and only its entry is left.
    ended: bool,
    /// When it started. Later is higher.
    since: i64,
    /// Its file, or empty when the system does not tell.
    name: String,
}

/// `id` and everything it started, itself first.
fn tree_of(id: u32, programs: &[Program]) -> Vec<u32> {
    let mut tree = vec![id];
    let mut at = 0;
    while let Some(parent) = tree.get(at).copied() {
        let started = programs.iter().filter(|program| program.parent == parent).map(|program| program.id);
        let new: Vec<u32> = started.filter(|id| !tree.contains(id)).collect();
        tree.extend(new);
        at += 1;
    }
    tree
}

/// Whether another program may write into this one, such as the first half of `make | eva run`. Also
/// when the system does not tell. Only a shell joins programs like that: what another program starts
/// beside Eva, such as a second Eva, has nothing to say to her.
#[cfg(unix)]
pub fn works_with_others() -> bool {
    use std::os::unix::fs::FileTypeExt;
    // Node gives a program that it starts a socket. A shell joins two programs with a pipe.
    !std::fs::metadata("/dev/fd/0").is_ok_and(|input| input.file_type().is_socket()) && is_joined(std::process::id(), &programs(0))
}

/// Windows tells the parent by its number. A program that ended can have had the same one, and then
/// it is not in the list.
#[cfg(windows)]
pub fn works_with_others() -> bool {
    use std::os::windows::process::CommandExt;
    let ask = "Get-CimInstance Win32_Process | Sort-Object CreationDate | ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId) $($_.Name)\" }";
    // A caller can start Eva with only System32 on PATH. Use the system program even
    // then, so an open input with no writer cannot keep the run waiting indefinitely.
    let system = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    let mut asks = Command::new(system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    asks.args(["-NoProfile", "-NonInteractive", "-Command", ask]).stdin(Stdio::null()).creation_flags(super::command::CREATE_NO_WINDOW);
    let said = asks.output().map(|said| String::from_utf8_lossy(&said.stdout).into_owned()).unwrap_or_default();
    is_joined(std::process::id(), &programs_in_order(&said))
}

#[cfg(not(any(unix, windows)))]
pub fn works_with_others() -> bool {
    true
}

/// Lines such as `7 1 eva.exe`, the program that started first at the top.
#[cfg(any(test, windows))]
fn programs_in_order(list: &str) -> Vec<Program> {
    let read = |(since, line): (usize, &str)| {
        let (id, rest) = line.trim().split_once(' ')?;
        let (parent, name) = rest.split_once(' ')?;
        Some(Program { name: name.into(), ..program([id, parent, "0"], "", since as i64)? })
    };
    list.lines().enumerate().filter_map(read).collect()
}

/// Shells, and the programs that people put in front of another one on such a line.
const JOINS: [&str; 24] = [
    "sh", "bash", "zsh", "dash", "ash", "ksh", "mksh", "fish", "nu", "csh", "tcsh", "busybox", "cmd", "powershell", "pwsh",
    "env", "nice", "time", "timeout", "gtimeout", "nohup", "sudo", "caffeinate", "stdbuf",
];

/// Whether a shell above `me` started another program before the one that led to `me`: in a line of
/// programs the one that writes comes first.
fn is_joined(me: u32, programs: &[Program]) -> bool {
    let of = |id: u32| programs.iter().find(|program| program.id == id);
    let Some(mut at) = of(me) else { return true };
    let mut above = vec![me];
    // Windows has its windows as programs. They write nothing.
    let writes = |program: &Program| !program.ended && !["conhost.exe", "openconsole.exe"].contains(&program.name.to_ascii_lowercase().as_str());
    while let Some(parent) = of(at.parent).filter(|parent| !above.contains(&parent.id) && is_shell(&parent.name)) {
        let is_before = |program: &&Program| (program.since, program.id) < (at.since, at.id);
        if programs.iter().filter(|program| program.parent == parent.id && program.id != at.id).filter(is_before).any(writes) {
            return true;
        }
        above.push(parent.id);
        at = parent;
    }
    // Some shells become the last program of their line, and the others are its children then.
    programs.iter().any(|program| program.parent == me && writes(program) && !["ps", "pgrep", "powershell.exe"].contains(&last_part(&program.name)))
}

/// A shell that a terminal began is called `-zsh`.
fn is_shell(name: &str) -> bool {
    let name = last_part(name).trim_start_matches('-').to_ascii_lowercase();
    JOINS.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}

fn last_part(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or(name)
}

/// Every program on this computer, or at least the group `_group` and what it started. Nothing when
/// the system does not tell.
#[cfg(target_os = "linux")]
fn programs(_group: u32) -> Vec<Program> {
    // A small image has no `ps`.
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    let read = |entry: std::fs::DirEntry| program_in_proc(&std::fs::read_to_string(entry.path().join("stat")).ok()?);
    entries.flatten().filter_map(read).collect()
}

#[cfg(not(target_os = "linux"))]
fn programs(group: u32) -> Vec<Program> {
    // Not how long each one runs: `ps` looks at the clock anew for each, so of two that started
    // together the later one can seem to be the older.
    let list = answer("ps", &["-A", "-o", "pid=,ppid=,pgid=,stat=,lstart=,comm="]);
    let programs: Vec<Program> = list.lines().filter_map(program_in_ps).collect();
    // The sandbox of a Mac forbids `ps`, because it runs as the administrator. `pgrep` does not.
    if programs.is_empty() { programs_of_a_group(group) } else { programs }
}

/// The programs of `group` and what they started, asked one by one. The numbers tell their order.
#[cfg(not(target_os = "linux"))]
fn programs_of_a_group(group: u32) -> Vec<Program> {
    let ask = |of: &str, id: u32| -> Vec<(u32, String)> {
        let id = id.to_string();
        let all = ["-al", of, id.as_str()];
        // Darwin `pgrep` skips ancestors without `-a`, which hides Eva and her shell in group 0.
        let args = if cfg!(target_os = "macos") && group == 0 { &all[..] } else { &all[1..] };
        answer("pgrep", args).lines().filter_map(program_in_pgrep).collect()
    };
    #[cfg(target_os = "macos")]
    let caller = (group == 0).then(|| (std::process::id(), std::os::unix::process::parent_id()));
    #[cfg(not(target_os = "macos"))]
    let caller = None;
    programs_from_group(group, caller, ask)
}

#[cfg(any(test, not(target_os = "linux")))]
fn programs_from_group(
    group: u32,
    caller: Option<(u32, u32)>,
    mut ask: impl FnMut(&str, u32) -> Vec<(u32, String)>,
) -> Vec<Program> {
    let members = ask("-g", group);
    let mut programs: Vec<Program> = Vec::new();
    // One that lost its parent belongs to the system.
    let mut next: Vec<(u32, u32, String)> = members.iter().map(|(id, name)| (*id, 1, name.clone())).collect();
    while let Some((id, parent, name)) = next.pop() {
        if let Some(known) = programs.iter_mut().find(|program| program.id == id) {
            known.parent = known.parent.max(parent);
            if known.name.is_empty() && !name.is_empty() {
                known.name = name;
            }
            continue;
        }
        let group = if members.iter().any(|(member, _)| *member == id) { group } else { 0 };
        programs.push(Program { id, parent, group, ended: false, since: 0, name });
        next.extend(ask("-P", id).into_iter().map(|(started, name)| (started, id, name)));
    }
    // An interactive shell puts a pipeline in a group of its own, outside the shell's group.
    if let Some((me, ppid)) = caller.filter(|&(_, ppid)| ppid > 1) {
        let orphan_with_peers = programs.len() > 1
            && programs.iter().any(|p| p.id == me && p.parent == 1)
            && !programs.iter().any(|p| p.id == ppid);
        if let Some((_, name)) = orphan_with_peers
            .then(|| ask("-g", ppid).into_iter().find(|(id, _)| *id == ppid))
            .flatten()
        {
            programs.push(Program { id: ppid, parent: 1, group: 0, ended: false, since: 0, name });
            for (started, _) in ask("-P", ppid) {
                if let Some(known) = programs.iter_mut().find(|p| p.id == started && p.parent == 1) {
                    known.parent = ppid;
                }
            }
        }
    }
    programs
}

/// `123` or `123 bash`.
#[cfg(any(test, not(target_os = "linux")))]
fn program_in_pgrep(line: &str) -> Option<(u32, String)> {
    let line = line.trim();
    let (id, name) = match line.split_once(char::is_whitespace) {
        Some((id, name)) => (id, name.trim()),
        None => (line, ""),
    };
    Some((id.parse().ok()?, name.to_string()))
}

/// What a small program prints, or nothing when it cannot run.
#[cfg(not(target_os = "linux"))]
fn answer(program: &str, args: &[&str]) -> String {
    #[cfg(target_os = "macos")]
    let program = match program {
        "ps" => "/bin/ps",
        "pgrep" => "/usr/bin/pgrep",
        _ => program,
    };
    let answer = Command::new(program).args(args).env("LC_ALL", "C").env("TZ", "UTC").stdin(Stdio::null()).output();
    answer.map(|answer| String::from_utf8_lossy(&answer.stdout).into_owned()).unwrap_or_default()
}

/// `7 1 7 S Wed Dec 23 00:30:05 2026 /bin/sh`. The rest of the line is when it started, and its file.
#[cfg(any(test, not(target_os = "linux")))]
fn program_in_ps(line: &str) -> Option<Program> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [id, parent, group, state, _, month, day, time, year, ref name @ ..] = fields[..] else { return None };
    let number = |text: &str| text.parse::<i64>().ok();
    let days = (number(year)? * 12 + MONTHS.iter().position(|name| *name == month)? as i64) * 31 + number(day)?;
    let clock = time.split(':').try_fold(0, |sum, part| Some(sum * 60 + number(part)?))?;
    Some(Program { name: name.join(" "), ..program([id, parent, group], state, days * 86_400 + clock)? })
}

/// `7 (name of any kind) S 1 7 …`. The 22nd field is when it started.
#[cfg(any(test, target_os = "linux"))]
fn program_in_proc(stat: &str) -> Option<Program> {
    let (id, rest) = stat.split_once(' ')?;
    let (name, rest) = rest.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let name = name.trim_start_matches('(').to_string();
    Some(Program { name, ..program([id, fields.get(1)?, fields.get(2)?], fields.first()?, fields.get(19)?.parse().ok()?)? })
}

fn program(numbers: [&str; 3], state: &str, since: i64) -> Option<Program> {
    let [id, parent, group] = numbers.map(|number| number.parse().ok());
    Some(Program { id: id?, parent: parent?, group: group?, ended: state.starts_with('Z'), since, name: String::new() })
}

fn signal(programs: &[u32], signal: &str) -> bool {
    programs.is_empty() || kill(signal, programs.iter().map(u32::to_string))
}

/// Whether the group of a command has a program left that the signal reached.
pub(super) fn signal_group(group: u32, signal: &str) -> bool {
    kill(signal, std::iter::once(format!("-{group}")))
}

/// Whether the signal reached one of them. Every shell can do this itself, and a small image has no
/// program for it. One by one, because some shells call it a failure when one of several has ended.
fn kill(signal: &str, targets: impl Iterator<Item = String>) -> bool {
    const EACH: &str = "reached=1; for one; do kill -s \"$0\" -- \"$one\" && reached=0; done; exit $reached";
    let shell = if cfg!(unix) { "/bin/sh" } else { "sh" };
    succeeds(Command::new(shell).env_clear().args(["-c", EACH, signal]).args(targets))
}

fn succeeds(command: &mut Command) -> bool {
    let quiet = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    quiet.status().is_ok_and(|status| status.success())
}

#[cfg(unix)]
pub(super) type Pipe = std::os::fd::OwnedFd;
#[cfg(not(unix))]
pub(super) type Pipe = ();

/// The end of a pipe that Eva reads, a second time.
#[cfg(unix)]
pub(super) fn copy_of(pipe: &Option<impl std::os::fd::AsFd>) -> Option<Pipe> {
    pipe.as_ref()?.as_fd().try_clone_to_owned().ok()
}

#[cfg(not(unix))]
pub(super) fn copy_of<P>(_: &Option<P>) -> Option<Pipe> {
    None
}

/// Let a small program read what a program that was left running still prints. Without a reader,
/// its next line after Eva has ended would end it too.
#[cfg(unix)]
pub(super) fn read_on(pipes: [Option<Pipe>; 2]) {
    use std::os::unix::process::CommandExt;
    for pipe in pipes.into_iter().flatten() {
        let mut reader = Command::new("/bin/cat");
        reader.stdin(pipe).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
        if let Ok(mut reader) = reader.spawn() {
            std::thread::spawn(move || reader.wait());
        }
    }
}

#[cfg(not(unix))]
pub(super) fn read_on(_: [Option<Pipe>; 2]) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_shell_joins_a_program_to_eva() {
        // 1 is what started everything, 9 is Eva.
        let joined = |list: &str| is_joined(9, &programs_in_order(&list.replace(", ", "\n")));
        for list in [
            "4 1 -zsh, 5 4 make, 9 4 eva",
            "4 1 cmd.exe, 6 4 conhost.exe, 5 4 make.exe, 9 4 eva.exe",
            "4 1 bash, 5 4 make, 6 4 timeout, 9 6 eva",
            "4 1 bash, 5 4 make, 6 4 bash, 9 6 eva",
            "4 1 node, 9 4 eva, 5 9 make",
            "4 1 node",
        ] {
            assert!(joined(list), "{list}");
        }
        for list in [
            "4 1 python3, 5 4 eva, 6 4 sleep, 9 4 eva, 10 9 ps",
            "4 1 node, 5 4 sh, 6 5 eva, 7 4 sh, 9 7 eva",
            "4 1 zsh, 5 4 python3, 6 4 tee, 9 5 eva",
            "4 1 zsh, 9 4 eva, 5 4 tee",
            "4 1 cmd.exe, 6 4 conhost.exe, 9 4 eva.exe, 7 9 powershell.exe",
            "4 1 bash, 9 4 eva",
        ] {
            assert!(!joined(list), "{list}");
        }
    }

    #[test]
    fn pgrep_fallback_recognizes_shell_and_pipeline_participants() {
        assert_eq!(program_in_pgrep("123"), Some((123, String::new())));
        assert_eq!(program_in_pgrep("  123  "), Some((123, String::new())));
        assert_eq!(program_in_pgrep("123 bash"), Some((123, "bash".into())));
        assert_eq!(program_in_pgrep("123   -zsh "), Some((123, "-zsh".into())));
        assert_eq!(program_in_pgrep("123 /bin/sh"), Some((123, "/bin/sh".into())));
        assert_eq!(program_in_pgrep("123 My App"), Some((123, "My App".into())));
        assert!(["", "   ", "abc bash"].iter().all(|line| program_in_pgrep(line).is_none()));

        let parse = |text: &str| text.lines().filter_map(program_in_pgrep).collect::<Vec<_>>();
        let joined = |me: u32, ppid: u32, answers: &[(&str, u32, &str)]| {
            let list = programs_from_group(0, Some((me, ppid)), |of, id| {
                answers.iter().find(|(a, b, _)| *a == of && *b == id).map(|(_, _, out)| parse(out)).unwrap_or_default()
            });
            is_joined(me, &list)
        };

        // Shell holds a FIFO open with no producer before Eva; pgrep child is ignored.
        assert!(!joined(105, 100, &[
            ("-g", 0, "100 sh\n105 eva\n"),
            ("-P", 100, "105 eva\n"),
            ("-P", 105, "106 pgrep\n"),
        ]));

        // Non-shell parent with earlier siblings does not join Eva.
        assert!(!joined(105, 100, &[
            ("-g", 0, "100 python3\n102 sleep\n105 eva\n"),
            ("-P", 100, "102 sleep\n105 eva\n"),
        ]));

        // Slow producer in a pipeline under a shell stays joined.
        assert!(joined(105, 100, &[
            ("-g", 0, "100 bash\n102 bash\n103 sleep\n105 eva\n"),
            ("-P", 100, "102 bash\n105 eva\n"),
            ("-P", 102, "103 sleep\n"),
        ]));

        // Shell that replaced itself with Eva still keeps the earlier producer as a child.
        assert!(joined(100, 50, &[
            ("-g", 0, "100 eva\n102 sh\n103 sleep\n"),
            ("-P", 100, "102 sh\n"),
            ("-P", 102, "103 sleep\n"),
        ]));

        // Interactive shell puts the pipeline in its own group while staying in its own group.
        assert!(joined(105, 50, &[
            ("-g", 0, "102 zsh\n103 sleep\n105 eva\n"),
            ("-P", 102, "103 sleep\n"),
            ("-g", 50, "50 -zsh\n"),
            ("-P", 50, "90 sleep\n102 zsh\n105 eva\n"),
        ]));

        // When pgrep returns nothing, stay conservative and assume stdin may have a writer.
        assert!(joined(105, 100, &[]));

        // External group lookup (group > 0) keeps plain PID-only parsing and group membership.
        let external = programs_from_group(70, None, |of, id| match (of, id) {
            ("-g", 70) => parse("70\n71\n"),
            ("-P", 70) => parse("71\n"),
            ("-P", 71) => parse("72\n"),
            _ => Vec::new(),
        });
        let mut summary: Vec<_> = external.iter().map(|p| (p.id, p.parent, p.group, p.name.as_str())).collect();
        summary.sort_unstable();
        assert_eq!(summary, [(70, 1, 70, ""), (71, 70, 70, ""), (72, 71, 0, "")]);
    }

    #[test]
    fn programs_are_read_as_each_system_lists_them() {
        let read = |program: Option<Program>| program.map(|p| (p.id, p.parent, p.group, p.ended, p.since));
        let proc = |name: &str| format!("70 ({name}) S 7 69 69 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0 8811 99 1");
        assert_eq!(read(program_in_proc(&proc("sleep"))), Some((70, 7, 69, false, 8811)));
        assert_eq!(read(program_in_proc(&proc("my (odd) Z 1 name"))), Some((70, 7, 69, false, 8811)));
        assert!(program_in_proc(&proc("sleep").replace(") S", ") Z")).unwrap().ended);
        assert_eq!(program_in_proc(&proc("my (odd) Z 1 name")).unwrap().name, "my (odd) Z 1 name");
        assert_eq!(program_in_ps("70 7 69 S Wed Dec  9 02:05:00 2026 /Applications/My App/sh").unwrap().name, "/Applications/My App/sh");
        assert!(["", "71 (sleep", "71 (sleep)", "71 (sleep) S 7"].iter().all(|line| program_in_proc(line).is_none()));
        let ps = |state: &str, started: &str| read(program_in_ps(&format!("  70     7    69 {state} {started}")));
        let (id, parent, group, ended, _) = ps("SN+", "Wed Dec  9 02:05:00 2026").unwrap();
        assert_eq!((id, parent, group, ended), (70, 7, 69, false));
        assert!(ps("Z", "Wed Dec  9 02:05:00 2026").unwrap().3);
        let starts = ["Thu Dec 31 23:59:59 2026", "Fri Jan  1 00:00:00 2027", "Sun Jan 31 09:00:00 2027", "Mon Feb  1 08:59:59 2027", "Mon Feb  1 09:00:00 2027"];
        assert!(starts.map(|started| ps("S", started).unwrap().4).is_sorted_by(|a, b| a < b));
        assert!(["", "70 7 69 Z", "70 7 69 S Wed Dec 9 soon 2026"].iter().all(|line| program_in_ps(line).is_none()));
    }

    /// Or everything would be stopped, also what was meant to stay.
    #[cfg(unix)]
    #[test]
    fn a_signal_that_reached_one_program_is_no_failure_when_another_has_ended() {
        let sleeps = || Command::new("sleep").arg("30").spawn().unwrap();
        let (mut there, mut ended) = (sleeps(), sleeps());
        ended.kill().unwrap();
        ended.wait().unwrap();
        assert!(signal(&[there.id(), ended.id()], "0") && signal(&[ended.id(), there.id()], "KILL"));
        there.wait().unwrap();
        assert!(!signal(&[there.id(), ended.id()], "0"));
    }

    /// A program with a session of its own that starts another one when it is asked to end.
    #[cfg(unix)]
    #[test]
    fn what_begins_while_a_command_is_stopped_ends_too() {
        use std::os::unix::process::CommandExt;
        let dir = std::env::temp_dir().join(format!("eva-stop-late-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let job = "trap 'sleep 300 & echo $! > late; exit' TERM; touch ready; while :; do sleep 0.1; done";
        let line = "perl -MPOSIX -e 'POSIX::setsid(); exec \"sh\", \"job.sh\"' & wait";
        std::fs::write(dir.join("job.sh"), job).unwrap();
        let mut shell = Command::new("sh").args(["-c", line]).current_dir(&dir).process_group(0).spawn().unwrap();
        let within = |what: &dyn Fn() -> bool| {
            let started = Instant::now();
            while !what() && started.elapsed() < Duration::from_secs(20) {
                std::thread::sleep(Duration::from_millis(20));
            }
            what()
        };
        assert!(within(&|| dir.join("ready").exists()));
        stop_all(&mut shell);
        let _ = shell.wait();
        let late: u32 = std::fs::read_to_string(dir.join("late")).unwrap().trim().parse().unwrap();
        let has_ended = within(&|| !signal(&[late], "0"));
        signal(&[late], "KILL");
        assert!(has_ended, "it went on");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn without_ps_the_programs_of_a_command_are_found_too() {
        use std::os::unix::process::CommandExt;
        let line = "sleep 31 & (sleep 32; true) & sleep 33; true";
        let mut shell = Command::new("sh").args(["-c", line]).process_group(0).spawn().unwrap();
        let id = shell.id();
        let known = |list: Vec<Program>| {
            let mut known: Vec<_> = list.iter().filter(|p| p.group == id && p.id != id).map(|p| (p.id, p.parent, p.group)).collect();
            known.sort_unstable();
            known
        };
        let started = Instant::now();
        while known(programs(id)).len() < 4 && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        let (with, without) = (known(programs(id)), known(programs_of_a_group(id)));
        let is_known = still_runs(id, &["sh", "-c", line]);
        stop_all(&mut shell);
        let _ = shell.wait();
        assert_eq!(with.len(), 4, "{with:?}");
        assert_eq!(with, without);
        assert!(is_known);
    }

    #[test]
    fn a_tree_has_what_was_started_by_what_was_started() {
        let list = [(1, 0), (5, 1), (9, 5), (7, 5), (8, 7), (6, 1), (0, 0)];
        let list = list.map(|(id, parent)| Program { id, parent, group: 5, ended: false, since: 0, name: String::new() });
        assert_eq!(tree_of(5, &list), [5, 9, 7, 8]);
        assert_eq!(tree_of(0, &list), [0, 1, 5, 6, 9, 7, 8], "one that names itself ends too");
    }

    #[test]
    fn a_shell_waits_for_what_it_started_after_its_jobs() {
        let list = [(5, 1), (6, 5), (16, 6), (7, 5), (17, 7), (8, 5)];
        let list = list.map(|(id, parent)| Program { id, parent, group: 5, ended: false, since: 0, name: String::new() });
        let front = |is_shell, own, waited| waited_for(5, is_shell, Jobs { own, waited_for: waited }, &list);
        assert_eq!(front(true, 1, false), (vec![7, 17, 8], true), "two programs with a pipe between them");
        assert_eq!(front(true, 3, false), (vec![8], true), "one job has ended");
        assert_eq!(front(true, 3, true), (vec![8], false), "it can be the last job");
        assert_eq!(front(true, 2, true), (vec![8], true));
        assert_eq!(front(false, 1, true), (vec![5, 7, 17, 8], true), "the last program took the place of the shell");
        assert_eq!(waited_for(17, true, Jobs { own: 1, waited_for: true }, &list), (vec![], false));
        let list = [(5, 1, 0), (99, 5, 1), (4, 5, 2)];
        let list = list.map(|(id, parent, since)| Program { id, parent, group: 5, ended: false, since, name: String::new() });
        assert_eq!(waited_for(5, true, Jobs { own: 1, waited_for: false }, &list).0, [4], "numbers begin again");
        let list = [(5, 1), (99_998, 5), (101, 5), (99_990, 5)];
        let list = list.map(|(id, parent)| Program { id, parent, group: 5, ended: false, since: 7, name: String::new() });
        assert_eq!(waited_for(5, true, Jobs { own: 2, waited_for: false }, &list).0, [101], "within one second too");
    }
}

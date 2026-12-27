//! Which sessions a program still has open. Two programs must never write to one session, so in
//! doubt a session counts as open.
//!
//! OMP and Codex keep the file of their session open. Claude Code and Hermes keep a list of the
//! programs that run and their sessions. The others show nothing, and neither does Windows.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::find::recent;
use crate::paths::{canonicalize_clean, is_valid_session_id};
use crate::readers::inside;
use crate::saved::{file_id, row_id};
use crate::stores::{stores, Env};

/// A program of this user that runs now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Program {
    pub pid: u32,
    /// The name of its file, without the folder.
    pub name: String,
    /// The folder it works in. `None` when the system did not say anything about the program.
    pub folder: Option<PathBuf>,
    /// The session files that it has open to write.
    pub files: Vec<PathBuf>,
}

/// Programs that may show nothing about their session, with the name of their file. A running one
/// then counts for the newest session of its folder.
const SILENT: [(&str, &str); 5] =
    [("pi", "Pi"), ("pi-rpc", "Pi"), ("codex", "Codex"), ("claude", "Claude Code"), ("opencode", "opencode")];

/// The ids of the sessions that a program still has open.
pub fn running(env: &dyn Env) -> BTreeSet<String> {
    let programs = env.programs();
    let (mut open, mut clear) = (BTreeSet::new(), HashSet::new());
    if programs.is_empty() {
        return open;
    }
    for store in ["OMP", "Pi", "Claude Code", "Codex"].iter().flat_map(|name| stores(env, name)) {
        // The system names the real path, and the id comes from the path as this user has it.
        let Ok(real) = canonicalize_clean(&store.root) else { continue };
        for program in &programs {
            for file in program.files.iter().filter_map(|file| file.strip_prefix(&real).ok()) {
                open.insert(file_id(&store.root.join(file)));
                clear.insert(program.pid);
            }
        }
    }
    // Without a list of programs the lists of Claude Code and Hermes are taken at their word.
    let unknown = programs.iter().all(|program| program.pid == 0);
    let runs = |pid: u32| unknown || programs.iter().any(|program| program.pid == pid);
    for store in stores(env, "Claude Code") {
        for (_, session) in claude_list(&store.home).into_iter().filter(|(pid, _)| runs(*pid) && clear.insert(*pid)) {
            let name = format!("{session}.jsonl");
            let files = inside(&store.root).into_iter().map(|folder| folder.join(&name));
            open.extend(files.filter(|file| file.is_file()).map(|file| file_id(&file)));
        }
    }
    for store in stores(env, "Hermes") {
        let entries = hermes_list(&store.home).into_iter().filter(|(pid, _)| runs(*pid));
        open.extend(entries.map(|(_, session)| row_id("Hermes", &session)));
    }
    // As many of the newest sessions of a folder as silent programs run there. Of any folder when
    // the system says nothing about a program, and then OMP is as silent as the others.
    let mut silent = BTreeMap::new();
    for program in programs.iter().filter(|program| !clear.contains(&program.pid)) {
        let folder = program.folder.as_ref().and_then(|folder| folder.to_str());
        let harness = SILENT.iter().find(|(name, _)| *name == program.name).map(|(_, harness)| *harness);
        if let Some(harness) = harness.or((folder.is_none() && program.name == "omp").then_some("OMP")) {
            *silent.entry((harness, folder)).or_insert(0) += 1;
        }
    }
    for ((harness, folder), count) in silent {
        open.extend(recent(env, folder, Some(harness), count).into_iter().map(|session| session.id));
    }
    open
}

fn entry(entry: &Value, id: &str) -> Option<(u32, String)> {
    let session = entry.get(id)?.as_str().filter(|session| is_valid_session_id(session))?;
    Some((entry.get("pid")?.as_u64()?.try_into().ok()?, session.into()))
}

/// Claude Code writes one small file for each of its programs, named after its number.
fn claude_list(home: &Path) -> Vec<(u32, String)> {
    let numbered = |file: &PathBuf| {
        let number = file.file_stem().and_then(|name| name.to_str()).unwrap_or_default();
        file.extension().is_some_and(|e| e == "json") && !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
    };
    let files = inside(&home.join("sessions")).into_iter().filter(numbered);
    files.filter_map(|file| entry(&small_json(&file)?, "sessionId")).collect()
}

fn hermes_list(home: &Path) -> Vec<(u32, String)> {
    let list = small_json(&home.join("runtime").join("active_sessions.json")).unwrap_or_default();
    let entries = list.get("entries").unwrap_or(&list).as_array().cloned().unwrap_or_default();
    entries.iter().filter_map(|one| entry(one, "session_id")).collect()
}

fn small_json(file: &Path) -> Option<Value> {
    crate::io::parse(&crate::io::head(file, 1024 * 1024).ok()?)
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn is_session_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "jsonl" || e == "zst")
}

#[cfg(target_os = "linux")]
pub(crate) fn programs() -> Vec<Program> {
    let found = from_proc(Path::new("/proc"));
    if found.is_empty() { any_may_run() } else { found }
}

/// Linux shows every program as a folder. Those of other users cannot be read and are left out.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn from_proc(proc: &Path) -> Vec<Program> {
    let program = |place: PathBuf| {
        let pid = place.file_name()?.to_str()?.parse().ok()?;
        let folder = std::fs::read_link(place.join("cwd")).ok()?;
        let name = std::fs::read_to_string(place.join("comm")).ok()?.trim().to_owned();
        // The last digit of the flags says whether a file is open to read (0) or to write.
        let written = |fd: &Path| {
            let info = std::fs::read_to_string(place.join("fdinfo").join(fd.file_name()?)).ok()?;
            let flags = info.lines().find_map(|line| line.strip_prefix("flags:"))?.trim();
            Some(u32::from_str_radix(flags, 8).ok()? & 3 != 0)
        };
        let open = |fd: PathBuf| std::fs::read_link(&fd).ok().filter(|to| is_session_file(to) && written(&fd) == Some(true));
        let files = inside(&place.join("fd")).into_iter().filter_map(open).collect();
        Some(Program { pid, name, folder: Some(folder), files })
    };
    inside(proc).into_iter().filter_map(program).collect()
}

#[cfg(target_os = "macos")]
pub(crate) fn programs() -> Vec<Program> {
    let mut found = from_ps(&said("/bin/ps", &["-x", "-o", "pid=,comm="]));
    if found.is_empty() {
        return any_may_run();
    }
    let agent = |p: &&Program| matches!(p.name.as_str(), "omp" | "bun" | "node") || SILENT.iter().any(|(name, _)| *name == p.name);
    let pids = found.iter().filter(agent).map(|p| p.pid.to_string()).collect::<Vec<_>>().join(",");
    if !pids.is_empty() {
        // Without -a the two choices would add up. -w leaves out warnings.
        from_lsof(&said("/usr/sbin/lsof", &["-nPw", "-a", "-p", &pids, "-d", "cwd,0-9999", "-F0pfan"]), &mut found);
        // Nothing is known about a program that ended meanwhile. It must not hold a session open.
        if found.iter().filter(agent).any(|p| p.folder.is_none()) {
            still_there(&said("/bin/ps", &["-x", "-o", "pid=,comm="]), &mut found);
        }
    }
    found
}

/// The list always holds at least Eva. An empty one says nothing, so each program may be running.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn any_may_run() -> Vec<Program> {
    let names = SILENT.iter().map(|(name, _)| *name).filter(|name| *name != "pi-rpc").chain(["omp"]);
    names.map(|name| Program { name: name.into(), ..Program::default() }).collect()
}

/// What a tool of the system printed within three seconds, whatever its exit code.
#[cfg(target_os = "macos")]
fn said(tool: &str, args: &[&str]) -> String {
    use std::io::Read;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    let child = Command::new(tool).args(args).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped()).spawn();
    let Ok(mut child) = child else { return String::new() };
    let Some(mut pipe) = child.stdout.take() else { return String::new() };
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = pipe.read_to_end(&mut out);
        let _ = tell.send(out);
    });
    let out = told.recv_timeout(Duration::from_secs(3)).unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(any(target_os = "macos", test))]
fn from_ps(listing: &str) -> Vec<Program> {
    let program = |line: &str| {
        let (pid, file) = line.trim().split_once(char::is_whitespace)?;
        let name = Path::new(file.trim()).file_name()?.to_str()?.to_owned();
        Some(Program { pid: pid.parse().ok()?, name, ..Program::default() })
    };
    listing.lines().filter_map(program).collect()
}

/// Leaves out the programs that show nothing and are not in a newer list any more. An empty list
/// says nothing, so then all of them stay.
#[cfg(any(target_os = "macos", test))]
fn still_there(listing: &str, programs: &mut Vec<Program>) {
    let now: HashSet<u32> = from_ps(listing).iter().map(|program| program.pid).collect();
    programs.retain(|program| program.folder.is_some() || now.is_empty() || now.contains(&program.pid));
}

/// Fields that end with a zero byte: p is the program, f the file, a how it is open and n its path.
#[cfg(any(target_os = "macos", test))]
fn from_lsof(listing: &str, programs: &mut [Program]) {
    let (mut pid, mut kind, mut access) = (0, "", "");
    for field in listing.split('\0').map(|field| field.trim_start_matches('\n')) {
        match field.split_at_checked(1) {
            Some(("p", number)) => pid = number.parse().unwrap_or(0),
            Some(("f", file)) => (kind, access) = (file, ""),
            Some(("a", how)) => access = how,
            Some(("n", path)) => {
                let Some(program) = programs.iter_mut().find(|p| p.pid == pid) else { continue };
                if kind == "cwd" {
                    program.folder = Some(path.into());
                } else if matches!(access, "w" | "u") && is_session_file(Path::new(path)) {
                    program.files.push(path.into());
                }
            }
            _ => {}
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn programs() -> Vec<Program> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answers_of_mac_tools_name_the_open_sessions() {
        let mut found = from_ps("  101 /opt/tools/omp\n  102 -zsh\n103 /Applications/An App/codex\n");
        let names: Vec<_> = found.iter().map(|p| (p.pid, p.name.as_str())).collect();
        assert_eq!(names, [(101, "omp"), (102, "-zsh"), (103, "codex")]);
        from_lsof(
            "p101\0\nfcwd\0a \0n/home/user/demo-repo\0\nf7\0au\0n/s/one.jsonl\0\nf8\0ar\0n/s/two.jsonl\0\nf9\0aw\0n/s/log.txt\0\n\
             p103\0\nfcwd\0n/home/user\0\nf3\0aw\0n/s/three.jsonl.zst\0\np999\0\nf3\0aw\0n/s/four.jsonl\0\n",
            &mut found,
        );
        assert_eq!(found[0].folder.as_deref(), Some(Path::new("/home/user/demo-repo")));
        assert_eq!(found[0].files, [PathBuf::from("/s/one.jsonl")], "a file that is only read is not a running session");
        assert_eq!(found[2].files, [PathBuf::from("/s/three.jsonl.zst")]);
        assert_eq!(found[1].files, Vec::<PathBuf>::new());
    }

    #[test]
    fn a_program_that_ended_while_eva_looked_holds_no_session_open() {
        let mut found = from_ps("101 omp\n102 omp\n103 codex\n");
        from_lsof("p101\0\nfcwd\0n/home/user/demo-repo\0\n", &mut found);
        let pids = |found: &[Program]| found.iter().map(|p| p.pid).collect::<Vec<_>>();
        still_there("", &mut found);
        assert_eq!(pids(&found), [101, 102, 103], "no newer list, so nobody is known to be gone");
        still_there("103 codex\n104 omp\n", &mut found);
        assert_eq!(pids(&found), [101, 103], "103 still runs and shows nothing, so it still counts");
    }

    #[test]
    fn without_a_list_of_programs_each_one_may_be_running() {
        let found = any_may_run();
        let names: Vec<_> = found.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["pi", "codex", "claude", "opencode", "omp"]);
        assert!(found.iter().all(|p| p.folder.is_none() && p.files.is_empty()), "the newest session of each counts as open");
    }

    #[cfg(unix)]
    #[test]
    fn linux_shows_open_sessions_as_links() {
        use std::os::unix::fs::symlink;
        let proc = std::env::temp_dir().join(format!("eva-proc-{}", std::process::id()));
        let place = proc.join("101");
        for folder in ["fd", "fdinfo"] {
            std::fs::create_dir_all(place.join(folder)).unwrap();
        }
        std::fs::create_dir_all(proc.join("self")).unwrap();
        std::fs::create_dir_all(proc.join("102")).unwrap();
        std::fs::write(place.join("comm"), "omp\n").unwrap();
        symlink("/home/user/demo-repo", place.join("cwd")).unwrap();
        for (fd, to, flags) in [("7", "/s/one.jsonl", "0102001"), ("8", "/s/two.jsonl", "0100000"), ("9", "/dev/null", "02")] {
            symlink(to, place.join("fd").join(fd)).unwrap();
            std::fs::write(place.join("fdinfo").join(fd), format!("pos:\t0\nflags:\t{flags}\nmnt_id:\t1\n")).unwrap();
        }
        let found = from_proc(&proc);
        let _ = std::fs::remove_dir_all(&proc);
        let folder = Some("/home/user/demo-repo".into());
        assert_eq!(found, [Program { pid: 101, name: "omp".into(), folder, files: vec!["/s/one.jsonl".into()] }]);
    }
}

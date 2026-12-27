//! How much memory and how many threads a program and everything it started use now.

use std::collections::BTreeMap;
use std::ops::AddAssign;
use std::process::Command;

use serde::{Deserialize, Serialize};

/// What a program and its children use together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    /// What the computer counts against the program, in bytes: the physical footprint on macOS,
    /// the proportional share (PSS) on Linux.
    pub memory: u64,
    /// Resident memory in bytes, with pages that other programs use too.
    pub resident: u64,
    pub threads: u64,
    pub processes: u64,
}

impl AddAssign for Use {
    fn add_assign(&mut self, other: Self) {
        self.memory += other.memory;
        self.resident += other.resident;
        self.threads += other.threads;
        self.processes += other.processes;
    }
}

/// Measure `root` and its children, their children and so on.
pub fn measure(root: u32) -> Result<Use, String> {
    let mut total = Use::default();
    for pid in family(root, &parents()?) {
        // One that ended in the meantime uses nothing any more.
        if let Some(used) = one(pid) {
            total += used;
        }
    }
    if total.processes == 0 {
        return Err(format!("the program with number {root} is not running"));
    }
    Ok(total)
}

fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program).args(args).output().map_err(|e| format!("could not run {program}: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every process and the one that started it.
fn parents() -> Result<BTreeMap<u32, u32>, String> {
    let list = output("ps", &["-axo", "pid=,ppid="])?;
    Ok(list.lines().filter_map(|line| {
        let mut numbers = line.split_whitespace().map(str::parse);
        Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
    }).collect())
}

fn family(root: u32, parents: &BTreeMap<u32, u32>) -> Vec<u32> {
    let mut found = vec![root];
    let mut next = 0;
    while next < found.len() {
        let parent = found[next];
        found.extend(parents.iter().filter(|(pid, p)| **p == parent && **pid != parent).map(|(pid, _)| *pid));
        next += 1;
    }
    found
}

#[cfg(target_os = "linux")]
fn one(pid: u32) -> Option<Use> {
    let read = |file: &str| std::fs::read_to_string(format!("/proc/{pid}/{file}")).ok();
    linux(&read("status")?, &read("smaps_rollup")?)
}

/// `status` and `smaps_rollup` of Linux, which count in kB.
#[cfg(any(target_os = "linux", test))]
fn linux(status: &str, rollup: &str) -> Option<Use> {
    let field = |text: &str, name: &str| -> Option<u64> {
        text.lines().find_map(|line| line.strip_prefix(name)?.split_whitespace().next()?.parse().ok())
    };
    Some(Use {
        memory: field(rollup, "Pss:")? * 1024,
        resident: field(rollup, "Rss:")? * 1024,
        threads: field(status, "Threads:")?,
        processes: 1,
    })
}

#[cfg(target_os = "macos")]
fn one(pid: u32) -> Option<Use> {
    let pid = pid.to_string();
    let footprint = output("/usr/bin/footprint", &["-p", &pid, "-f", "bytes", "--noCategories"]).ok()?;
    let resident: u64 = output("ps", &["-o", "rss=", "-p", &pid]).ok()?.trim().parse().ok()?;
    // One line for each thread, under a line of titles.
    let threads = output("ps", &["-M", "-p", &pid]).ok()?.lines().count().saturating_sub(1) as u64;
    Some(Use { memory: footprint_bytes(&footprint)?, resident: resident * 1024, threads, processes: 1 })
}

#[cfg(any(target_os = "macos", test))]
fn footprint_bytes(text: &str) -> Option<u64> {
    text.lines().find_map(|line| line.trim().strip_prefix("phys_footprint:")?.split_whitespace().next()?.parse().ok())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn one(_pid: u32) -> Option<Use> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_a_program_started_belongs_to_it() {
        let parents = BTreeMap::from([(2, 1), (3, 2), (4, 3), (5, 1), (6, 2)]);
        assert_eq!(family(2, &parents), [2, 3, 6, 4]);
    }

    #[test]
    fn the_numbers_of_both_systems_are_read() {
        let status = "Name:\tdemo\nThreads:\t7\n";
        let rollup = "00400000-7fff ---p 00000000 00:00 0 [rollup]\nRss:            2048 kB\nPss:            1024 kB\nPss_Dirty:  9 kB\n";
        assert_eq!(linux(status, rollup), Some(Use { memory: 1 << 20, resident: 2 << 20, threads: 7, processes: 1 }));
        let mac = "Auxiliary data:\n    phys_footprint: 10322472 B\n    phys_footprint_peak: 20000000 B\n";
        assert_eq!(footprint_bytes(mac), Some(10_322_472));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn this_program_can_be_measured() {
        let used = measure(std::process::id()).unwrap();
        assert!(used.memory > 100_000 && used.resident > 100_000 && used.threads >= 1, "{used:?}");
    }
}

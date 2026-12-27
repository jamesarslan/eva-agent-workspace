//! What a work copy asks this computer: which programs work in it, and whether GitHub merged it.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::freehand_chat::resolve_cli_bin;
use crate::route::{run_bounded_in, BinEnv};

/// The two questions, so tests can answer them without a computer or a network.
#[derive(Clone, Copy)]
pub(in crate::work_sessions) struct Machine {
    /// Running programs of this person with the folder each one works in. `Err` when that
    /// cannot be told, which keeps every copy.
    pub programs: fn(folders: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String>,
    /// The number of a merged pull request of this branch whose last commit is `tip`.
    pub merged_pull: fn(folder: &Path, branch: &str, tip: &str) -> Result<Option<u64>, String>,
}

impl Default for Machine {
    fn default() -> Self {
        Self { programs, merged_pull }
    }
}

#[cfg(target_os = "linux")]
fn programs(_: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String> {
    let list = std::fs::read_dir("/proc").map_err(|e| e.to_string())?;
    // Programs of other people do not answer. They cannot work in this person's private folder.
    let found: Vec<(PathBuf, String)> = list
        .flatten()
        .filter(|entry| entry.file_name().to_str().is_some_and(|name| name.bytes().all(|b| b.is_ascii_digit())))
        .filter_map(|entry| {
            let folder = std::fs::read_link(entry.path().join("cwd")).ok()?;
            let name = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
            Some((folder, name.trim().to_string()))
        })
        .collect();
    if found.is_empty() { Err("the list of programs is not readable.".into()) } else { Ok(found) }
}

#[cfg(target_os = "macos")]
fn programs(_: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String> {
    // SAFETY: getuid only reads the id of this process's user.
    let user = unsafe { libc::getuid() }.to_string();
    let argv = ["/usr/sbin/lsof", "-nP", "-a", "-u", &user, "-d", "cwd", "-Fpcn"].map(String::from);
    let (_, out, _) = crate::approvals_exec::run_bounded_capped(&argv, Duration::from_secs(20), 8 * 1024 * 1024);
    read_lsof(&out, std::process::id())
}

/// `p<id>`, `c<name>` and `n<folder>` lines. A list without Eva itself is not complete.
#[cfg(any(target_os = "macos", test))]
fn read_lsof(out: &str, own: u32) -> Result<Vec<(PathBuf, String)>, String> {
    let (mut found, mut name, mut complete) = (Vec::new(), String::new(), false);
    for line in out.lines() {
        match line.split_at_checked(1) {
            Some(("p", id)) => complete |= id == own.to_string(),
            Some(("c", program)) => name = program.to_string(),
            Some(("n", folder)) => found.push((PathBuf::from(folder), name.clone())),
            _ => {}
        }
    }
    if complete { Ok(found) } else { Err("the list of programs is not complete.".into()) }
}

/// Windows has no list of the folders programs work in, but it refuses to open such a folder for
/// deletion.
#[cfg(windows)]
fn programs(folders: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const SHARE_ALL: u32 = 7;
    const FOLDERS: u32 = 0x0200_0000;
    const SHARING_VIOLATION: i32 = 32;
    let mut found = Vec::new();
    let mut open = folders.to_vec();
    while let Some(folder) = open.pop() {
        let tried = std::fs::OpenOptions::new().access_mode(DELETE).share_mode(SHARE_ALL).custom_flags(FOLDERS).open(&folder);
        match tried {
            Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => {
                found.push((folder, "a program".to_string()));
                continue;
            }
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
        for entry in std::fs::read_dir(&folder).map_err(|e| e.to_string())?.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                open.push(entry.path());
            }
        }
    }
    Ok(found)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn programs(_: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, String> {
    Err("this system does not say.".into())
}

/// Ask GitHub's own tool, with the sign-in it has already.
fn merged_pull(folder: &Path, branch: &str, tip: &str) -> Result<Option<u64>, String> {
    let gh = resolve_cli_bin(&BinEnv::from_process(), "gh").ok_or("GitHub's tool gh is not installed.")?;
    let args = ["pr", "list", "--state", "merged", "--head", branch, "--limit", "20", "--json", "number,headRefOid"];
    let (ok, out) = run_bounded_in(&gh, &args, Some(folder), Duration::from_secs(20)).ok_or("gh did not answer in time.")?;
    if !ok {
        let line = out.lines().map(str::trim).find(|l| !l.is_empty());
        return Err(line.unwrap_or("gh did not answer.").to_string());
    }
    read_pulls(&out, tip)
}

/// Only a pull request that ended at exactly this commit shows that nothing is missing from it.
fn read_pulls(out: &str, tip: &str) -> Result<Option<u64>, String> {
    let list = out.lines().find(|l| l.starts_with('[')).unwrap_or_default();
    let list: Vec<Value> = serde_json::from_str(list).map_err(|_| "gh gave an answer that Eva cannot read.")?;
    Ok(list.iter().find(|pull| pull["headRefOid"] == tip).and_then(|pull| pull["number"].as_u64()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_list_without_eva_is_not_trusted() {
        let out = "p10\ncnode\nfcwd\nn/home/user/a b\np20\ncsh\nfcwd\nn/\n";
        assert!(read_lsof(out, 30).is_err());
        assert!(read_lsof("", 30).is_err());
        let found = read_lsof(out, 20).unwrap();
        assert_eq!(found[0], (PathBuf::from("/home/user/a b"), "node".to_string()));
        assert_eq!(found[1].1, "sh");
    }

    #[test]
    fn only_a_pull_request_with_the_same_last_commit_counts() {
        let out = "[{\"headRefOid\":\"aaa\",\"number\":4},{\"headRefOid\":\"bbb\",\"number\":7}]\n\n";
        assert_eq!(read_pulls(out, "bbb"), Ok(Some(7)));
        assert_eq!(read_pulls(out, "ccc"), Ok(None));
        assert_eq!(read_pulls("[]", "bbb"), Ok(None));
        assert!(read_pulls("sign in first", "bbb").is_err());
    }
}

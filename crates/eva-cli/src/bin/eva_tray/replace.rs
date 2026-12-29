//! Before the installer replaces or removes Eva's programs: end the ones that run from that
//! folder, and only those, and note how to start Eva again.

use std::path::{Path, PathBuf};

use serde::Deserialize;

const PROGRAMS: [&str; 5] = ["eva-tray.exe", "eva-d.exe", "eva.exe", "wb.exe", "eva-evals.exe"];
/// Lies beside the copy of this program that the installer runs. The installer reads it.
#[cfg(windows)]
const NOTE: &str = "eva-was-running.txt";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Running {
    process_id: u32,
    executable_path: Option<String>,
    command_line: Option<String>,
}

impl Running {
    fn name(&self) -> String {
        self.executable_path
            .as_deref()
            .and_then(|path| path.rsplit('\\').next())
            .unwrap_or_default()
            .to_ascii_lowercase()
    }
}

/// PowerShell always serializes an array, even when it found nothing.
/// A failed query must never be treated as permission to overwrite files.
fn running(answer: &str) -> Option<Vec<Running>> {
    serde_json::from_str(answer).ok()
}

/// Eva's programs in exactly this folder, the tray first: she ends her daemon herself.
fn in_folder(all: Vec<Running>, folder: &Path, me: u32) -> Vec<Running> {
    let folder = folder.display().to_string().trim_end_matches('\\').to_lowercase();
    let mut own: Vec<Running> = all
        .into_iter()
        .filter(|p| p.process_id != me && PROGRAMS.contains(&p.name().as_str()))
        .filter(|p| {
            p.executable_path
                .as_deref()
                .and_then(|path| path.rsplit_once('\\'))
                .is_some_and(|(at, _)| at.to_lowercase() == folder)
        })
        .collect();
    own.sort_by_key(|p| PROGRAMS.iter().position(|name| *name == p.name()));
    own
}

/// The words after `eva-tray.exe` that bring back what ran, or `None` when Eva did not run.
fn start_again(own: &[Running]) -> Option<String> {
    let ran = own.iter().find(|p| ["eva-tray.exe", "eva-d.exe"].contains(&p.name().as_str()))?;
    let home = ran.command_line.as_deref().and_then(home_in).map(PathBuf::from);
    let command = eva_setup::windows_app::start_command(Path::new(""), home.as_deref());
    Some(command.trim_start_matches("\"\" ").to_owned())
}

fn home_in(command_line: &str) -> Option<&str> {
    let (_, rest) = command_line.split_once("--home")?;
    let rest = rest.strip_prefix(['=', ' '])?.trim_start();
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => rest.split_whitespace().next(),
    }
    .filter(|home| !home.is_empty())
}

/// Probe the actual files as well as the process list. A scanner, another
/// user or a process starting between snapshots can still hold a file.
/// OpenExisting never creates, truncates or changes any installed file.
#[cfg(windows)]
fn busy(folder: &Path, names: &[&str]) -> Option<&'static str> {
    use std::os::windows::fs::OpenOptionsExt;
    const WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
    PROGRAMS.iter().copied().find(|name| {
        if !names.contains(name) {
            return false;
        }
        match std::fs::OpenOptions::new().access_mode(WRITE_AND_DELETE).share_mode(0).open(folder.join(name)) {
            Ok(_) => false,
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    })
}

#[cfg(windows)]
fn wait_for_files(folder: &Path, names: &[&str]) -> Result<(), u8> {
    for attempt in 0..=20 {
        let Some(name) = busy(folder, names) else {
            return Ok(());
        };
        if attempt == 20 {
            // The installer names the locked program before it replaces anything.
            return Err(match name {
                "eva.exe" => 10,
                "wb.exe" => 11,
                "eva-evals.exe" => 12,
                "eva-d.exe" => 13,
                _ => 14,
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn stop_in(folder: &Path) -> std::process::ExitCode {
    std::process::ExitCode::from(prepare(folder).err().unwrap_or(0))
}

#[cfg(windows)]
fn prepare(folder: &Path) -> Result<(), u8> {
    use std::time::{Duration, Instant};

    let me = std::env::current_exe().map_err(|_| 2u8)?;
    // The uninstaller runs this helper in place. Setup uses a temporary copy.
    let installing = !eva_setup::paths_match(me.parent().ok_or(2u8)?, folder);
    if installing {
        // Do not interrupt a terminal session, or stop the tray for a blocked update.
        wait_for_files(folder, &["eva.exe", "wb.exe", "eva-evals.exe"])?;
    }
    let left = || ask().map(|all| in_folder(all, folder, std::process::id())).ok_or(2u8);
    let own = left()?;
    if installing {
        if let Some(words) = start_again(&own) {
            std::fs::write(me.with_file_name(NOTE), format!("\u{feff}{words}\r\n")).map_err(|_| 2u8)?;
        }
    }
    let since = Instant::now();
    for tray in own.iter().filter(|p| p.name() == "eva-tray.exe") {
        end(tray.process_id, &[]);
    }
    loop {
        let still = left()?;
        if still.is_empty() {
            return if installing { wait_for_files(folder, &PROGRAMS) } else { Ok(()) };
        }
        if since.elapsed() > Duration::from_secs(30) {
            return Err(1);
        }
        let waits_for_tray = still[0].name() == "eva-tray.exe" && since.elapsed() < Duration::from_secs(6);
        if !waits_for_tray {
            for p in &still {
                if !installing || matches!(p.name().as_str(), "eva-tray.exe" | "eva-d.exe") {
                    end(p.process_id, &["/F"]);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(windows)]
fn ask() -> Option<Vec<Running>> {
    let names = PROGRAMS.map(|name| format!("Name='{name}'")).join(" OR ");
    let script = format!(
        "$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.Encoding]::UTF8;\
         $items=@(Get-CimInstance Win32_Process -Filter \"{names}\" | Select-Object ProcessId,ExecutablePath,CommandLine);\
         ConvertTo-Json -Compress -InputObject $items"
    );
    let out = super::hidden("WindowsPowerShell\\v1.0\\powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    running(std::str::from_utf8(&out.stdout).ok()?.trim_start_matches('\u{feff}').trim())
}

#[cfg(windows)]
fn end(pid: u32, how: &[&str]) {
    let _ = super::hidden("taskkill.exe").args(["/PID", &pid.to_string()]).args(how).output();
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVA: &str = r"C:\Users\Demo User\AppData\Local\Programs\Eva";

    fn process(id: u32, path: &str, words: &str) -> String {
        serde_json::json!({ "ProcessId": id, "ExecutablePath": path, "CommandLine": format!("\"{path}\"{words}") })
            .to_string()
    }

    #[test]
    fn only_evas_programs_in_the_replaced_folder_are_ended() {
        let list = [
            process(10, &format!(r"{EVA}\eva-d.exe"), " --home C:\\Users\\demo\\.eva-runtime"),
            process(11, &format!(r"{}\eva-tray.exe", EVA.to_uppercase()), ""),
            process(12, r"D:\Other Eva\eva-d.exe", ""),
            process(13, &format!(r"{EVA}\other.exe"), ""),
            process(14, &format!(r"{EVA}\old\eva.exe"), ""),
            process(15, &format!(r"{EVA}\eva-tray.exe"), " --stop-in"),
            r#"{"ProcessId":16,"ExecutablePath":null,"CommandLine":null}"#.to_owned(),
        ]
        .join(",");
        let own = in_folder(running(&format!("[{list}]")).unwrap(), Path::new(&format!(r"{EVA}\")), 15);
        assert_eq!(own.iter().map(|p| p.process_id).collect::<Vec<_>>(), [11, 10]);
        assert_eq!(
            start_again(&own).as_deref(),
            Some("--no-open"),
            "the tray decides, and it ran with the usual folder"
        );

        let cli = process(10, r"C:\Eva\eva.exe", " chat");
        assert_eq!(start_again(&running(&format!("[{cli}]")).unwrap()), None);
    }

    #[test]
    fn process_lookup_failure_is_not_an_empty_folder() {
        assert_eq!(running("[]"), Some(Vec::new()));
        for bad in ["", "Access denied", "null", "[{}]", "[{"] {
            assert_eq!(running(bad), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_cli_blocks_replacement_without_changing_any_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("eva.exe");
        std::fs::write(&exe, b"old version").unwrap();
        let handle = std::fs::OpenOptions::new().read(true).share_mode(0).open(&exe).unwrap();
        assert_eq!(busy(dir.path(), &PROGRAMS), Some("eva.exe"));
        drop(handle);
        assert_eq!(busy(dir.path(), &PROGRAMS), None);
        assert_eq!(std::fs::read(exe).unwrap(), b"old version");
    }

    #[test]
    fn a_second_data_folder_comes_back_with_the_same_words() {
        let with = |words: &str| {
            start_again(&[serde_json::from_str(&process(10, r"C:\Eva\eva-d.exe", words)).unwrap()]).unwrap()
        };
        assert_eq!(with(r#" --home "D:\Eva data""#), r#"--home "D:\Eva data" --no-open"#);
        assert_eq!(with(r" --home D:\eva"), r#"--home "D:\eva" --no-open"#);
        assert_eq!(with(r"  --home=D:\eva --x"), r#"--home "D:\eva" --no-open"#);
    }
}

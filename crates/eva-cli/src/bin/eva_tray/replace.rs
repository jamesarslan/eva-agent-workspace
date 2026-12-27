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
        self.executable_path.as_deref().and_then(|path| path.rsplit('\\').next()).unwrap_or_default().to_ascii_lowercase()
    }
}

/// `ConvertTo-Json` writes one program without a list around it, and none as nothing at all.
fn running(answer: &str) -> Vec<Running> {
    serde_json::from_str::<Vec<Running>>(answer)
        .or_else(|_| serde_json::from_str::<Running>(answer).map(|one| vec![one]))
        .unwrap_or_default()
}

/// Eva's programs in exactly this folder, the tray first: she ends her daemon herself.
fn in_folder(all: Vec<Running>, folder: &Path, me: u32) -> Vec<Running> {
    let folder = folder.display().to_string().trim_end_matches('\\').to_lowercase();
    let mut own: Vec<Running> = all
        .into_iter()
        .filter(|p| p.process_id != me && PROGRAMS.contains(&p.name().as_str()))
        .filter(|p| p.executable_path.as_deref().and_then(|path| path.rsplit_once('\\')).is_some_and(|(at, _)| at.to_lowercase() == folder))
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

#[cfg(windows)]
pub(super) fn stop_in(folder: &Path) -> std::process::ExitCode {
    use std::time::{Duration, Instant};

    let left = || in_folder(running(&ask()), folder, std::process::id());
    let own = left();
    let me = std::env::current_exe().unwrap_or_default();
    if me.parent().is_some_and(|at| !eva_setup::paths_match(at, folder)) {
        if let Some(words) = start_again(&own) {
            // The first three bytes tell the installer that a folder name may have any letters.
            let _ = std::fs::write(me.with_file_name(NOTE), format!("\u{feff}{words}\r\n"));
        }
    }
    let since = Instant::now();
    for tray in own.iter().filter(|p| p.name() == "eva-tray.exe") {
        // She takes her icon away and ends her daemon.
        end(tray.process_id, &[]);
    }
    loop {
        let still = left();
        if still.is_empty() {
            return std::process::ExitCode::SUCCESS;
        }
        if since.elapsed() > Duration::from_secs(30) {
            return std::process::ExitCode::from(1);
        }
        let waits_for_tray = still[0].name() == "eva-tray.exe" && since.elapsed() < Duration::from_secs(6);
        if !waits_for_tray {
            still.iter().for_each(|p| end(p.process_id, &["/T", "/F"]));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(windows)]
fn ask() -> String {
    let names = PROGRAMS.map(|name| format!("Name='{name}'")).join(" OR ");
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8;\
         Get-CimInstance Win32_Process -Filter \"{names}\" | Select-Object ProcessId,ExecutablePath,CommandLine | ConvertTo-Json -Compress"
    );
    let out = super::hidden("WindowsPowerShell\\v1.0\\powershell.exe").args(["-NoProfile", "-NonInteractive", "-Command", &script]).output();
    out.map(|out| String::from_utf8_lossy(&out.stdout).trim_start_matches('\u{feff}').trim().to_owned()).unwrap_or_default()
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
        serde_json::json!({ "ProcessId": id, "ExecutablePath": path, "CommandLine": format!("\"{path}\"{words}") }).to_string()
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
        let own = in_folder(running(&format!("[{list}]")), Path::new(&format!(r"{EVA}\")), 15);
        assert_eq!(own.iter().map(|p| p.process_id).collect::<Vec<_>>(), [11, 10]);
        assert_eq!(start_again(&own).as_deref(), Some("--no-open"), "the tray decides, and it ran with the usual folder");

        assert_eq!(running(&process(10, r"C:\Eva\eva.exe", "")).len(), 1);
        assert!(running("").is_empty());
        assert_eq!(start_again(&running(&process(10, r"C:\Eva\eva.exe", " chat"))), None);
    }

    #[test]
    fn a_second_data_folder_comes_back_with_the_same_words() {
        let with = |words: &str| start_again(&running(&process(10, r"C:\Eva\eva-d.exe", words))).unwrap();
        assert_eq!(with(r#" --home "D:\Eva data""#), r#"--home "D:\Eva data" --no-open"#);
        assert_eq!(with(r" --home D:\eva"), r#"--home "D:\eva" --no-open"#);
        assert_eq!(with(r"  --home=D:\eva --x"), r#"--home "D:\eva" --no-open"#);
    }
}

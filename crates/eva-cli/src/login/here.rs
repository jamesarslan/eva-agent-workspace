//! What a sign-in needs of this computer. Tests put a computer of their own in its place.

use eva_turns::codex::Servers;
use eva_endpoints::{KeyTrouble, ModelFacts};
use eva_plugins::openrouter::{Begun, NoKey};
use eva_plugins::sign_ins::Program;
use eva_plugins::Vault;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long a sign-in in the browser may take, as Codex itself allows for its code.
const PATIENCE: Duration = Duration::from_secs(15 * 60);

pub(super) trait Here: Send + Sync {
    /// A program on the search path.
    fn find(&self, program: &str) -> Option<PathBuf>;
    /// The person sits at another computer, so no browser may open on this one.
    fn far(&self) -> bool;
    fn open(&self, url: &str) -> Result<(), String>;
    fn codex(&self) -> Arc<Servers>;
    /// The model servers that answer on this computer: their name, and how many models they have.
    fn servers(&self) -> Vec<(String, usize)>;
    /// Run the command of a vendor in this terminal. Says whether it worked.
    fn install(&self, command: &str) -> bool;
    fn patience(&self) -> Duration {
        PATIENCE
    }
    /// Ask a service once whether it takes a key, and for its models.
    fn check(&self, address: &str, key: &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble>;
    fn check_vertex(&self, key: &str, model: &str) -> Result<(), String>;
    fn check_service_account(&self, path: &Path) -> Result<(), String>;
    /// The code of OpenRouter's page becomes a key.
    fn exchange(&self, begun: &Begun, code: &str) -> Result<String, NoKey>;
    fn vault(&self, data: &Path) -> Box<dyn Vault>;
    /// Run a command of a vendor's program in this terminal. Says whether it worked.
    fn run(&self, program: &Program, args: &[&str]) -> bool;
    /// What the program itself says. `None` when it says nothing clear.
    fn signed_in(&self, program: &Program) -> Option<bool>;
    /// Whether the sign-in of Google Cloud is there. Nobody opens it.
    fn google_signed_in(&self) -> bool;
    /// The Google Cloud project that Eva uses.
    fn project(&self) -> Option<String>;
    /// The one that gcloud uses.
    fn usual_project(&self) -> Option<String>;
    fn set_project(&self, project: &str) -> Result<(), String>;
}

/// What the status command of a program said. It can name the account, so nobody shows it.
fn read_status(worked: bool, out: &[u8], err: &[u8]) -> Option<bool> {
    if let Some(says) = serde_json::from_slice::<serde_json::Value>(out).ok().and_then(|said| said["loggedIn"].as_bool()) {
        return Some(says);
    }
    if worked {
        return Some(true);
    }
    let said = [out, err].map(|bytes| String::from_utf8_lossy(bytes).to_lowercase()).concat();
    ["not signed in", "not logged in"].iter().any(|no| said.contains(no)).then_some(false)
}

pub(super) struct ThisComputer;

/// No test asks the programs, the browser or the servers of whoever runs it.
#[cfg(test)]
impl Here for ThisComputer {
    fn find(&self, _: &str) -> Option<PathBuf> {
        None
    }
    fn far(&self) -> bool {
        false
    }
    fn open(&self, _: &str) -> Result<(), String> {
        Err("No browser in a test.".into())
    }
    fn codex(&self) -> Arc<Servers> {
        Servers::installed()
    }
    fn servers(&self) -> Vec<(String, usize)> {
        Vec::new()
    }
    fn install(&self, _: &str) -> bool {
        false
    }
    fn check(&self, _: &str, _: &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble> {
        Err(KeyTrouble::Away)
    }
    fn check_vertex(&self, _: &str, _: &str) -> Result<(), String> {
        Err("No service in a test.".into())
    }
    fn check_service_account(&self, _: &Path) -> Result<(), String> {
        Err("No service in a test.".into())
    }
    fn exchange(&self, _: &Begun, _: &str) -> Result<String, NoKey> {
        Err(NoKey::Away)
    }
    fn vault(&self, _: &Path) -> Box<dyn Vault> {
        Box::new(eva_plugins::MemoryVault::default())
    }
    fn run(&self, _: &Program, _: &[&str]) -> bool {
        false
    }
    fn signed_in(&self, _: &Program) -> Option<bool> {
        None
    }
    fn google_signed_in(&self) -> bool {
        false
    }
    fn project(&self) -> Option<String> {
        None
    }
    fn usual_project(&self) -> Option<String> {
        None
    }
    fn set_project(&self, _: &str) -> Result<(), String> {
        Err("No settings in a test.".into())
    }
}

#[cfg(not(test))]
impl Here for ThisComputer {
    fn find(&self, program: &str) -> Option<PathBuf> {
        if program == "npm" {
            crate::program_lookup::find_program(program)
        } else {
            crate::program_lookup::find_agent(program)
        }
    }

    fn far(&self) -> bool {
        crate::clipboard::far()
    }

    fn open(&self, url: &str) -> Result<(), String> {
        if !crate::browser::has_desktop() {
            return Err("No window can open here.".into());
        }
        crate::browser::show(url)
    }

    fn codex(&self) -> Arc<Servers> {
        Servers::installed()
    }

    fn servers(&self) -> Vec<(String, usize)> {
        eva_endpoints::scan(None).endpoints.into_iter().map(|server| (server.label, server.models.len())).collect()
    }

    fn install(&self, command: &str) -> bool {
        let mut shell = if cfg!(windows) {
            // Windows' own, not a file with this name in the folder of a project.
            let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
            let mut shell = std::process::Command::new(system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
            shell.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", command]);
            shell
        } else {
            let mut shell = std::process::Command::new("sh");
            shell.args(["-c", command]);
            shell
        };
        shell.current_dir(crate::base::home_dir()).env_remove("EVA_API_BEARER_TOKEN");
        shell.status().is_ok_and(|status| status.success())
    }

    fn check(&self, address: &str, key: &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble> {
        eva_endpoints::check_key(address, key)
    }

    fn check_vertex(&self, key: &str, model: &str) -> Result<(), String> {
        crate::lanes_cmd::check_google_key(key, model)
    }

    fn check_service_account(&self, path: &Path) -> Result<(), String> {
        crate::lanes_cmd::verify_service_account_file(path)
    }

    fn exchange(&self, begun: &Begun, code: &str) -> Result<String, NoKey> {
        begun.key(code)
    }

    fn vault(&self, data: &Path) -> Box<dyn Vault> {
        Box::new(crate::base::CliVault::open(data))
    }

    fn run(&self, program: &Program, args: &[&str]) -> bool {
        command(program).is_some_and(|mut command| command.args(args).status().is_ok_and(|status| status.success()))
    }

    fn signed_in(&self, program: &Program) -> Option<bool> {
        // Without a command for it the program itself would open.
        if program.status.is_empty() {
            return None;
        }
        let (worked, out, err) = quiet(program, program.status)?;
        read_status(worked, &out, &err)
    }

    fn google_signed_in(&self) -> bool {
        eva_router::cached_google_credentials(Some(&crate::base::home_dir()))
    }

    fn project(&self) -> Option<String> {
        use crate::settings_cmd::{load_settings, SettingsOverrides};
        load_settings(&SettingsOverrides::default()).ok()?.vertex_project.value.or_else(crate::front::models::project_of_environment)
    }

    fn usual_project(&self) -> Option<String> {
        let (worked, out, _) = quiet(&eva_plugins::sign_ins::GCLOUD, &["config", "get-value", "project"])?;
        let project = String::from_utf8(out).ok()?.trim().to_string();
        (worked && !project.is_empty() && project != "(unset)" && !project.contains(char::is_whitespace)).then_some(project)
    }

    fn set_project(&self, project: &str) -> Result<(), String> {
        crate::settings_cmd::change("vertex.project", Some(project)).map(drop)
    }
}

/// The program as the person would start it, without what Eva keeps for herself.
#[cfg(not(test))]
fn command(program: &Program) -> Option<std::process::Command> {
    let mut command = std::process::Command::new(crate::program_lookup::find_agent(program.command)?);
    command.env_remove("EVA_API_BEARER_TOKEN");
    if program.command == "gcloud" {
        let (name, value) = eva_router::GCLOUD_KEEPS_NO_LOG;
        command.env(name, value);
    }
    Some(command)
}

/// Ask a program something short. `None` when it does not answer in time.
#[cfg(not(test))]
fn quiet(program: &Program, args: &[&str]) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    use std::process::Stdio;
    let mut command = command(program)?;
    // A project can bring settings of its own for the program.
    command.args(args).current_dir(std::env::temp_dir()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().ok()?;
    let end = std::time::Instant::now() + Duration::from_secs(15);
    while child.try_wait().ok()?.is_none() {
        if std::time::Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let out = child.wait_with_output().ok()?;
    Some((out.status.success(), out.stdout, out.stderr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_of_a_program_counts() {
        assert_eq!(read_status(true, br#"{"loggedIn": true, "email": "owner@example.com"}"#, b""), Some(true));
        assert_eq!(read_status(false, br#"{"loggedIn": false}"#, b""), Some(false));
        assert_eq!(read_status(false, b"", b"Error: Not signed in; run login"), Some(false));
        assert_eq!(read_status(true, b"", b""), Some(true));
        assert_eq!(read_status(false, b"", b"unknown command"), None);
    }
}

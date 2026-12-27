//! Which useful programs this computer has, in one line for the agent of a Work session, so that it
//! tries them itself instead of asking how. Eva looks for them at most once an hour, in the
//! background. It starts none of them, asks no server and opens no secret: a sign-in shows only by
//! the file that the program's own tool leaves behind.
use crate::db::EvaDb;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const HOUR: Duration = Duration::from_secs(3600);
const PROGRAMS: &[&str] = &[
    "git", "gh", "glab", "gcloud", "aws", "az", "kubectl", "helm", "terraform", "docker", "podman", "node", "npm", "pnpm", "bun",
    "python3", "uv", "cargo", "go", "java", "ffmpeg", "jq", "rg", "psql", "sqlite3",
];

#[derive(Default)]
struct Known {
    line: String,
    at: Option<Instant>,
    looking: bool,
}

fn known() -> &'static Mutex<Known> {
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    KNOWN.get_or_init(Mutex::default)
}

/// A service starts with a short PATH. Add the usual folders of this person's own programs behind
/// it, so that a command of the agent finds them like a terminal does. Runs before any thread.
pub(crate) fn reach() {
    let Some(path) = std::env::var_os("PATH") else { return };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    // Named after a program in the first folder, so that this folder stays first.
    let first = std::env::split_paths(&path).next().unwrap_or_default().join("eva");
    if let Some(longer) = crate::work_sessions::harness_path_env(&first, Some(&path), home.as_deref(), &|dir| dir.is_dir()) {
        std::env::set_var("PATH", longer);
    }
}

/// The line for the prompt. The first session looks for itself, later ones get what is known.
pub(crate) fn line(db: &EvaDb) -> String {
    // Tests must not depend on what is installed.
    if cfg!(test) {
        return String::new();
    }
    let mut now = known().lock().unwrap_or_else(|e| e.into_inner());
    let old = now.at.is_none_or(|at| at.elapsed() > HOUR);
    if old && !now.looking {
        now.looking = true;
        let look = || {
            let line = describe(&Here::of_this_computer());
            let mut now = known().lock().unwrap_or_else(|e| e.into_inner());
            *now = Known { line, at: Some(Instant::now()), looking: false };
        };
        if now.at.is_none() {
            drop(now);
            look();
            now = known().lock().unwrap_or_else(|e| e.into_inner());
        } else {
            std::thread::spawn(look);
        }
    }
    // A line of file names only, but nothing leaves without the usual look for secrets.
    db.secrets_vault.scrub_output(&now.line)
}

/// Where to look, so that tests can use a folder of their own.
struct Here {
    path: Vec<PathBuf>,
    home: PathBuf,
    env: fn(&str) -> Option<OsString>,
}

impl Here {
    fn of_this_computer() -> Self {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
        let path = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect()).unwrap_or_default();
        Self { path, home, env: |name| std::env::var_os(name) }
    }

    fn has(&self, program: &str) -> bool {
        let name = if cfg!(windows) { [format!("{program}.exe"), format!("{program}.cmd")] } else { [program.into(), String::new()] };
        self.path.iter().any(|dir| name.iter().any(|name| !name.is_empty() && dir.join(name).is_file()))
    }

    fn folder(&self, variable: &str, usual: &str) -> PathBuf {
        (self.env)(variable).map_or_else(|| self.home.join(usual), PathBuf::from)
    }

    /// Whether the program's own tool left a sign-in behind. Only that it is there, never what it says.
    fn signed_in(&self, program: &str) -> bool {
        match program {
            "gh" => (self.env)("GH_TOKEN").is_some() || self.folder("GH_CONFIG_DIR", ".config/gh").join("hosts.yml").is_file(),
            "gcloud" => {
                let folder = self.folder("CLOUDSDK_CONFIG", ".config/gcloud");
                let name = std::fs::read_to_string(folder.join("active_config")).unwrap_or_default();
                let name = if name.trim().is_empty() { "default" } else { name.trim() };
                let settings = std::fs::read_to_string(folder.join("configurations").join(format!("config_{name}")));
                settings.is_ok_and(|text| text.lines().any(|line| line.trim_start().starts_with("account")))
            }
            "aws" => (self.env)("AWS_PROFILE").is_some() || ["credentials", "config"].iter().any(|file| self.home.join(".aws").join(file).is_file()),
            "az" => self.folder("AZURE_CONFIG_DIR", ".azure").join("azureProfile.json").is_file(),
            "kubectl" => self.folder("KUBECONFIG", ".kube/config").is_file(),
            _ => false,
        }
    }
}

fn describe(here: &Here) -> String {
    let found: Vec<String> = PROGRAMS.iter().filter(|program| here.has(program)).map(|program| match here.signed_in(program) {
        true => format!("{program} (an account is set)"),
        false => (*program).to_string(),
    }).collect();
    if found.is_empty() {
        return String::new();
    }
    format!("\n\nPrograms on this computer: {}. Use them yourself and read their help when you need it, instead of asking the person how. An account that is set may still have ended.", found.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_what_is_here_and_no_account() {
        let home = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = home.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let suffix = if cfg!(windows) { ".exe" } else { "" };
        for program in ["git", "gcloud", "gh", "aws"] {
            write(&format!("bin/{program}{suffix}"), "");
        }
        write(".config/gcloud/configurations/config_default", "[core]\naccount = someone@example.com\n");
        write(".config/gh/hosts.yml", "github.com:\n  oauth_token: demo-token\n");
        let here = Here { path: vec![home.path().join("bin")], home: home.path().into(), env: |_| None };
        let line = describe(&here);
        assert!(line.contains("git, gh (an account is set), gcloud (an account is set), aws. Use them yourself"), "{line}");
        assert!(!line.contains("example.com") && !line.contains("demo-token") && !line.contains("docker"), "{line}");
        // Another configuration without an account.
        write(".config/gcloud/active_config", "work");
        write(".config/gcloud/configurations/config_work", "[core]\nproject = demo\n");
        assert!(describe(&here).contains("gcloud, aws."), "{}", describe(&here));
        assert_eq!(describe(&Here { path: vec![], home: home.path().into(), env: |_| None }), "");
    }
}

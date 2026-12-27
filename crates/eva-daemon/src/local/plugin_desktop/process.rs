//! One DSH profile per review. Its stdin, child process and empty profile
//! belong to this request. A dropped browser request also drops both children.
use super::{apps, cause::Permission, desktop, question, Action, BROKEN};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::process::{Child, Command};
use tokio::time::timeout;

/// The question itself closes after 40 seconds.
const ANSWER: Duration = Duration::from_secs(45);

pub(super) trait Device: Sync {
    fn start(&self, home: &Path) -> impl Future<Output = Result<Server, &'static str>> + Send;
    fn confirm(&self, action: Action<'_>) -> impl Future<Output = bool> + Send;
    /// The apps of this computer, or `None` where Eva cannot list them.
    fn apps(&self) -> impl Future<Output = Option<Vec<apps::App>>> + Send;
}

pub(super) struct Server {
    pub input: Pin<Box<dyn AsyncWrite + Send>>,
    pub output: BufReader<Pin<Box<dyn AsyncRead + Send>>>,
    pub child: Option<(Child, tempfile::TempDir)>,
}

impl Server {
    pub async fn close(self) {
        drop(self.input);
        if let Some((mut child, _temp)) = self.child {
            // DSH disposes the agent and its helper connection at EOF.
            if timeout(Duration::from_secs(3), child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
        }
    }
}

pub(super) struct System<'a>(pub(super) Option<&'a str>);

fn clean(cmd: &mut Command, root: &Path) {
    cmd.kill_on_drop(true)
        .env_clear()
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "TMP",
        "TEMP",
        "TMPDIR",
    ] {
        cmd.env(name, root);
    }
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
        if let Some(windows) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", &windows)
                .env("WINDIR", &windows)
                .env("PATH", Path::new(&windows).join("System32"));
        }
    }
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
}

pub(super) fn profile(node: &Path, entry: &Path, root: &Path) -> Command {
    let mut cmd = Command::new(node);
    clean(&mut cmd, root);
    cmd.arg(entry)
        .args(["--profile", "cua-mcp"])
        .env("DSH_HOME", root.join("profile"))
        .env("DSH_CUA_WORKSPACE", root.join("workspace"))
        .env("DSH_CUA_CONSENT", "elicit")
        .env("DSH_PERMISSION_MODE", "read-only")
        .env("LANG", "en_US.UTF-8")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped());
    cmd
}

impl Device for System<'_> {
    async fn apps(&self) -> Option<Vec<apps::App>> {
        apps::list().await
    }

    async fn start(&self, home: &Path) -> Result<Server, &'static str> {
        let home = home.to_path_buf();
        let (node, entry) = tokio::task::spawn_blocking(move || desktop::program(&home))
            .await
            .map_err(|_| BROKEN)?
            .ok_or(BROKEN)?;
        let temp = tempfile::tempdir().map_err(|_| BROKEN)?;
        let mut child = profile(&node, &entry, temp.path())
            .spawn()
            .map_err(|_| BROKEN)?;
        Ok(Server {
            input: Box::pin(child.stdin.take().ok_or(BROKEN)?),
            output: BufReader::new(Box::pin(child.stdout.take().ok_or(BROKEN)?)),
            child: Some((child, temp)),
        })
    }

    async fn confirm(&self, action: Action<'_>) -> bool {
        let (title, text) = question::words(&action, self.0);
        if let Some(app) = eva_notify::app::find() {
            return question::ask(&app, &title, &text, ANSWER).await;
        }
        let Some(mut cmd) = prompt() else {
            return false;
        };
        let Ok(temp) = tempfile::tempdir() else {
            return false;
        };
        clean(&mut cmd, temp.path());
        // The script is constant. The selected display name is data only.
        cmd.env("EVA_REQUEST", format!("{title}\n\n{text}"));
        match timeout(ANSWER, cmd.output()).await {
            Ok(Ok(out)) => {
                out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "approved"
            }
            _ => false,
        }
    }
}

/// Only one of two constant pages. The person flips the switch there.
pub(super) fn settings(page: Permission) -> Option<Command> {
    let page = match page {
        Permission::Accessibility => "Privacy_Accessibility",
        Permission::ScreenRecording => "Privacy_ScreenCapture",
    };
    cfg!(target_os = "macos").then(|| {
        let mut cmd = Command::new("/usr/bin/open");
        cmd.arg(format!("x-apple.systempreferences:com.apple.preference.security?{page}"));
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        cmd
    })
}

pub(super) async fn open_settings(page: Permission) -> bool {
    let Some(mut cmd) = settings(page) else { return false };
    timeout(Duration::from_secs(10), cmd.status()).await.is_ok_and(|done| done.is_ok_and(|status| status.success()))
}

#[cfg(target_os = "macos")]
fn prompt() -> Option<Command> {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args(["-e", r#"set reply to display dialog (system attribute "EVA_REQUEST") with title "Eva · Computer Use" buttons {"Deny", "Allow once"} default button 1 cancel button 1 with icon note giving up after 40"#,
        "-e", r#"if (not (gave up of reply)) and (button returned of reply is "Allow once") then return "approved""#]);
    Some(cmd)
}

#[cfg(windows)]
fn prompt() -> Option<Command> {
    let root = std::env::var_os("SystemRoot")?;
    let path = Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    if !path.is_absolute() {
        return None;
    }
    let mut cmd = Command::new(path);
    cmd.args(["-NoProfile", "-NonInteractive", "-Command",
        r#"Add-Type -AssemblyName System.Windows.Forms; if ([System.Windows.Forms.MessageBox]::Show($env:EVA_REQUEST, 'Eva - Computer Use', 'YesNo', 'Question', 'Button2') -eq 'Yes') { [Console]::WriteLine('approved') }"#]);
    Some(cmd)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn prompt() -> Option<Command> {
    None
}

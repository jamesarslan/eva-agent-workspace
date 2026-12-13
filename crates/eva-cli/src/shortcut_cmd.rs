//! Create, preview, or remove a desktop shortcut for Eva (`eva shortcut`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use clap::Args;
use eva_setup::{Platform, RealHost, SetupHost};
use serde::{Deserialize, Serialize};

use crate::open_cmd::{read_configured_bind, resolve_app_address};
use crate::setup_cmd::{daemon_data_dir, resolve_daemon_bin};
use crate::{emit_error, out_line, print_json, Style};

#[derive(Args)]
pub(crate) struct ShortcutArgs {
    /// Preview the shortcut path and contents without writing or deleting any files.
    #[arg(long)]
    pub(crate) dry_run: bool,

    /// Remove the Eva desktop shortcut (and helper launcher script on Windows).
    #[arg(long)]
    pub(crate) remove: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShortcutOutput {
    pub(crate) action: String,
    pub(crate) dry_run: bool,
    pub(crate) platform: String,
    pub(crate) shortcut_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) launcher_path: Option<String>,
    pub(crate) url: String,
    pub(crate) changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) preview: Option<String>,
}

/// Host abstraction so desktop shortcut creation/removal is fully testable in temp directories.
pub(crate) trait ShortcutHost {
    fn platform(&self) -> Platform;
    fn home_dir(&self) -> Option<PathBuf>;
    fn eva_bin(&self) -> PathBuf;
    fn daemon_bin(&self) -> PathBuf;
    fn data_dir(&self) -> PathBuf;
    fn windows_lnk_matches(&self, lnk_path: &Path, launcher: &Path) -> Result<bool, String>;
    fn create_windows_lnk(
        &self,
        lnk_path: &Path,
        target: &Path,
        arguments: &str,
        working_dir: &Path,
        description: &str,
    ) -> Result<(), String>;
}

pub(crate) struct SystemShortcutHost {
    setup_host: RealHost,
}

impl SystemShortcutHost {
    pub(crate) fn new() -> Self {
        Self {
            setup_host: RealHost::new(),
        }
    }

    // Shell.Application supports Unicode paths. WScript.Shell.CreateShortcut
    // replaces characters outside the active ANSI code page with question marks.
    // Keep literal paths (including quotes in the arguments) out of PowerShell source.
    fn windows_link_command(lnk_path: &Path, action: &str) -> Command {
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!(
                "$ErrorActionPreference = 'Stop'; \
                 $shell = New-Object -ComObject Shell.Application; \
                 $dir = $shell.NameSpace([IO.Path]::GetDirectoryName($env:EVA_LINK_PATH)); \
                 $sc = $dir.ParseName([IO.Path]::GetFileName($env:EVA_LINK_PATH)).GetLink; \
                 {action}"
            ))
            .env("EVA_LINK_PATH", lnk_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        cmd
    }
}

impl ShortcutHost for SystemShortcutHost {
    fn platform(&self) -> Platform {
        self.setup_host.platform()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        // Prefer USERPROFILE on Windows (and in isolated test environments) before HOME.
        #[cfg(windows)]
        {
            std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from)
                })
        }
        #[cfg(not(windows))]
        {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("USERPROFILE")
                        .filter(|v| !v.is_empty())
                        .map(PathBuf::from)
                })
        }
    }

    fn eva_bin(&self) -> PathBuf {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("eva"))
    }

    fn daemon_bin(&self) -> PathBuf {
        resolve_daemon_bin(self.setup_host.platform())
    }

    fn data_dir(&self) -> PathBuf {
        daemon_data_dir(&self.setup_host.home_dir())
    }

    fn windows_lnk_matches(&self, lnk_path: &Path, launcher: &Path) -> Result<bool, String> {
        // A link we cannot read must not be overwritten or removed either.
        let output = Self::windows_link_command(
            lnk_path,
            "if ($sc.Path -ne $env:EVA_LINK_TARGET -or $sc.Arguments -ne $env:EVA_LINK_ARGS) { exit 1 }",
        )
        .env("EVA_LINK_TARGET", WINDOWS_SCRIPT_HOST)
        .env("EVA_LINK_ARGS", format!("\"{}\"", launcher.display()))
        .output()
        .map_err(|e| format!("Could not check Windows shortcut '{}': {e}", lnk_path.display()))?;
        Ok(output.status.success())
    }

    fn create_windows_lnk(
        &self,
        lnk_path: &Path,
        target: &Path,
        arguments: &str,
        working_dir: &Path,
        description: &str,
    ) -> Result<(), String> {
        // Shell.Application needs a directory entry to open as a link.
        let created = match fs::File::create_new(lnk_path) {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(format!("Could not create '{}': {e}", lnk_path.display())),
        };
        let result = Self::windows_link_command(
            lnk_path,
            "$sc.Path = $env:EVA_LINK_TARGET; \
             $sc.Arguments = $env:EVA_LINK_ARGS; \
             $sc.WorkingDirectory = $env:EVA_LINK_DIR; \
             $sc.Description = $env:EVA_LINK_DESCRIPTION; \
             $sc.Save($env:EVA_LINK_PATH)",
        )
        .env("EVA_LINK_TARGET", target)
        .env("EVA_LINK_ARGS", arguments)
        .env("EVA_LINK_DIR", working_dir)
        .env("EVA_LINK_DESCRIPTION", description)
        .output();
        if created && !result.as_ref().is_ok_and(|output| output.status.success()) {
            let _ = fs::remove_file(lnk_path);
        }
        let status =
            result.map_err(|e| format!("Could not run powershell.exe to create shortcut: {e}"))?;
        if !status.status.success() {
            let err = String::from_utf8_lossy(&status.stderr);
            return Err(format!(
                "Could not create Windows shortcut '{}': {}",
                lnk_path.display(),
                err.trim()
            ));
        }
        Ok(())
    }
}

fn platform_slug(platform: Platform) -> &'static str {
    match platform {
        Platform::Linux => "linux",
        Platform::MacOs => "macos",
        Platform::Windows => "windows",
    }
}

fn shortcut_paths(platform: Platform, home: &Path, data_dir: &Path) -> (PathBuf, Option<PathBuf>) {
    match platform {
        Platform::Linux => (
            home.join(".local")
                .join("share")
                .join("applications")
                .join("eva.desktop"),
            None,
        ),
        Platform::MacOs => (home.join("Desktop").join("Eva.command"), None),
        Platform::Windows => (
            home.join("Desktop").join("Eva.lnk"),
            Some(data_dir.join("Eva-launcher.vbs")),
        ),
    }
}

const WINDOWS_SCRIPT_HOST: &str = r"C:\Windows\System32\wscript.exe";

fn windows_shortcut_path(
    host: &dyn ShortcutHost,
    primary: &Path,
    launcher: &Path,
) -> Result<PathBuf, String> {
    // Keep the link discoverable for updates and removal after a port change.
    let profile = launcher
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("profile");
    let alternate = primary.with_file_name(format!("Eva ({profile}).lnk"));
    let mut available = None;
    // Prefer this profile's existing shortcut, even if the primary name became free.
    for path in [primary, alternate.as_path()] {
        if !path
            .try_exists()
            .map_err(|e| format!("Could not check '{}': {e}", path.display()))?
        {
            available.get_or_insert_with(|| path.to_path_buf());
        } else if host.windows_lnk_matches(path, launcher)? {
            return Ok(path.to_path_buf());
        }
    }
    available.ok_or_else(|| {
        format!("Eva.lnk and Eva ({profile}).lnk belong to other launchers. Rename one and try again.")
    })
}

fn linux_desktop_entry(eva_bin: &Path) -> String {
    let exe = eva_bin.display().to_string().replace('"', "\\\"");
    format!(
        "[Desktop Entry]\n\
         Version=1.0\n\
         Type=Application\n\
         Name=Eva\n\
         Comment=Open Eva's web interface\n\
         Exec=\"{exe}\" open --app\n\
         Icon=eva\n\
         Terminal=false\n\
         Categories=Utility;Development;\n"
    )
}

fn macos_command_script(eva_bin: &Path) -> String {
    let exe = eva_bin.display().to_string().replace('"', "\\\"");
    format!("#!/bin/sh\nexec \"{exe}\" open --app\n")
}

fn windows_vbs_launcher(daemon_bin: &Path, data_dir: &Path, url: &str) -> String {
    let daemon = daemon_bin.display().to_string().replace('"', "\"\"");
    let data = data_dir.display().to_string().replace('"', "\"\"");
    let app_url = url.replace('"', "\"\"");
    // Run expands %variables% once. Pass the daemon path as a value so names such
    // as %TEMP% in a directory are taken literally. Restore the launcher's own
    // environment before opening the browser.
    format!(
        "Option Explicit\r\n\
         Dim shell, fso, env, oldHome, oldDaemon, appUrl, edgePath, chromePath\r\n\
         Set shell = CreateObject(\"WScript.Shell\")\r\n\
         Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\n\
         Set env = shell.Environment(\"PROCESS\")\r\n\
         oldHome = env(\"EVA_HOME\")\r\n\
         oldDaemon = env(\"EVA_SHORTCUT_DAEMON\")\r\n\
         env(\"EVA_HOME\") = \"{data}\"\r\n\
         env(\"EVA_SHORTCUT_DAEMON\") = \"{daemon}\"\r\n\
         appUrl = \"{app_url}\"\r\n\
         On Error Resume Next\r\n\
         shell.Run \"\"\"%EVA_SHORTCUT_DAEMON%\"\"\", 0, False\r\n\
         env(\"EVA_HOME\") = oldHome\r\n\
         env(\"EVA_SHORTCUT_DAEMON\") = oldDaemon\r\n\
         WScript.Sleep 600\r\n\
         edgePath = \"C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe\"\r\n\
         If Not fso.FileExists(edgePath) Then edgePath = \"C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe\"\r\n\
         chromePath = \"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe\"\r\n\
         If fso.FileExists(edgePath) Then\r\n\
           shell.Run \"\"\"\" & edgePath & \"\"\" --app=\" & appUrl, 1, False\r\n\
         ElseIf fso.FileExists(chromePath) Then\r\n\
           shell.Run \"\"\"\" & chromePath & \"\"\" --app=\" & appUrl, 1, False\r\n\
         Else\r\n\
           shell.Run appUrl, 1, False\r\n\
         End If\r\n"
    )
}

fn windows_script_bytes(script: &str) -> Vec<u8> {
    // Windows Script Host reads scripts without a BOM using the local ANSI code page.
    if script.is_ascii() {
        return script.as_bytes().to_vec();
    }
    std::iter::once(0xfeff)
        .chain(script.encode_utf16())
        .flat_map(u16::to_le_bytes)
        .collect()
}

pub(crate) fn run_shortcut(args: &ShortcutArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let host = SystemShortcutHost::new();
    run_shortcut_with_host(args, &host, json, style)
}

pub(crate) fn run_shortcut_with_host(
    args: &ShortcutArgs,
    host: &dyn ShortcutHost,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let platform = host.platform();
    let Some(home) = host.home_dir() else {
        return emit_error(
            "Could not find your home directory (HOME or USERPROFILE is not set).",
            json,
            1,
        );
    };
    let mut data_dir = host.data_dir();
    if platform == Platform::Windows {
        // Explorer's working folder can differ from the shell where the link was made.
        data_dir = std::path::absolute(&data_dir)?;
    }
    let bind = match read_configured_bind(&data_dir) {
        Ok(b) => b,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let (_, _, url) = match resolve_app_address(&bind) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let (mut shortcut_path, launcher_path) = shortcut_paths(platform, &home, &data_dir);
    if let Some(launcher) = &launcher_path {
        shortcut_path = match windows_shortcut_path(host, &shortcut_path, launcher) {
            Ok(path) => path,
            Err(msg) => return emit_error(&msg, json, 1),
        };
    }

    if args.remove {
        let shortcut_exists = shortcut_path.exists();
        let launcher_exists = launcher_path.as_ref().is_some_and(|p| p.exists());
        let changed = shortcut_exists || launcher_exists;

        if !args.dry_run {
            if shortcut_exists {
                if let Err(e) = fs::remove_file(&shortcut_path) {
                    return emit_error(
                        &format!(
                            "Could not remove shortcut '{}': {e}",
                            shortcut_path.display()
                        ),
                        json,
                        1,
                    );
                }
            }
            if let Some(lp) = &launcher_path {
                if lp.exists() {
                    if let Err(e) = fs::remove_file(lp) {
                        return emit_error(
                            &format!("Could not remove launcher '{}': {e}", lp.display()),
                            json,
                            1,
                        );
                    }
                }
            }
        }

        let output = ShortcutOutput {
            action: "remove".to_string(),
            dry_run: args.dry_run,
            platform: platform_slug(platform).to_string(),
            shortcut_path: shortcut_path.display().to_string(),
            launcher_path: launcher_path.as_ref().map(|p| p.display().to_string()),
            url,
            changed,
            preview: None,
        };
        if json {
            return print_json(&output);
        }
        if args.dry_run {
            if changed {
                out_line(&format!(
                    "Would remove desktop shortcut at {}",
                    output.shortcut_path
                ))?;
                if let Some(lp) = &output.launcher_path {
                    out_line(&format!("Would remove launcher script at {lp}"))?;
                }
            } else {
                out_line(&format!(
                    "No desktop shortcut found at {} (nothing to remove).",
                    output.shortcut_path
                ))?;
            }
        } else if changed {
            out_line(&style.green(&format!(
                "Removed desktop shortcut at {}.",
                output.shortcut_path
            )))?;
        } else {
            out_line(&format!(
                "No desktop shortcut was present at {}.",
                output.shortcut_path
            ))?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    // Create action
    let eva_bin = host.eva_bin();
    let daemon_bin = host.daemon_bin();
    let content = match platform {
        Platform::Linux => linux_desktop_entry(&eva_bin),
        Platform::MacOs => macos_command_script(&eva_bin),
        Platform::Windows => windows_vbs_launcher(&daemon_bin, &data_dir, &url),
    };

    if !args.dry_run {
        if let Some(parent) = shortcut_path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                return emit_error(
                    &format!("Could not create folder '{}': {e}", parent.display()),
                    json,
                    1,
                );
            }
        }
        match platform {
            Platform::Linux => {
                if let Err(e) = fs::write(&shortcut_path, &content) {
                    return emit_error(
                        &format!(
                            "Could not write desktop entry '{}': {e}",
                            shortcut_path.display()
                        ),
                        json,
                        1,
                    );
                }
            }
            Platform::MacOs => {
                if let Err(e) = fs::write(&shortcut_path, &content) {
                    return emit_error(
                        &format!(
                            "Could not write launcher '{}': {e}",
                            shortcut_path.display()
                        ),
                        json,
                        1,
                    );
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let perms = fs::Permissions::from_mode(0o755);
                    if let Err(e) = fs::set_permissions(&shortcut_path, perms) {
                        return emit_error(
                            &format!(
                                "Could not mark '{}' executable: {e}",
                                shortcut_path.display()
                            ),
                            json,
                            1,
                        );
                    }
                }
            }
            Platform::Windows => {
                let lp = launcher_path
                    .as_ref()
                    .expect("Windows platform always has a launcher_path");
                if let Some(parent) = lp.parent() {
                    if let Err(e) = fs::create_dir_all(parent) {
                        return emit_error(
                            &format!("Could not create folder '{}': {e}", parent.display()),
                            json,
                            1,
                        );
                    }
                }
                if let Err(e) = fs::write(lp, windows_script_bytes(&content)) {
                    return emit_error(
                        &format!("Could not write launcher script '{}': {e}", lp.display()),
                        json,
                        1,
                    );
                }
                let wscript = PathBuf::from(WINDOWS_SCRIPT_HOST);
                let wscript_args = format!("\"{}\"", lp.display());
                if let Err(msg) = host.create_windows_lnk(
                    &shortcut_path,
                    &wscript,
                    &wscript_args,
                    &data_dir,
                    "Open Eva in its own window",
                ) {
                    return emit_error(&msg, json, 1);
                }
            }
        }
    }

    let output = ShortcutOutput {
        action: "create".to_string(),
        dry_run: args.dry_run,
        platform: platform_slug(platform).to_string(),
        shortcut_path: shortcut_path.display().to_string(),
        launcher_path: launcher_path.as_ref().map(|p| p.display().to_string()),
        url,
        changed: true,
        preview: args.dry_run.then_some(content),
    };

    if json {
        return print_json(&output);
    }

    if args.dry_run {
        out_line(&format!(
            "Would create desktop shortcut at {}",
            output.shortcut_path
        ))?;
        if let Some(lp) = &output.launcher_path {
            out_line(&format!("Would write silent launcher script at {lp}"))?;
        }
        out_line(&format!("App URL: {}", output.url))?;
    } else {
        out_line(&style.green(&format!(
            "Created desktop shortcut at {}.",
            output.shortcut_path
        )))?;
        if let Some(lp) = &output.launcher_path {
            out_line(&format!("Silent launcher script: {lp}"))?;
        }
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct FakeShortcutHost {
        platform: Platform,
        home: PathBuf,
        eva_bin: PathBuf,
        daemon_bin: PathBuf,
        data_dir: PathBuf,
    }

    impl ShortcutHost for FakeShortcutHost {
        fn platform(&self) -> Platform {
            self.platform
        }

        fn home_dir(&self) -> Option<PathBuf> {
            Some(self.home.clone())
        }

        fn eva_bin(&self) -> PathBuf {
            self.eva_bin.clone()
        }

        fn daemon_bin(&self) -> PathBuf {
            self.daemon_bin.clone()
        }

        fn data_dir(&self) -> PathBuf {
            self.data_dir.clone()
        }

        fn windows_lnk_matches(&self, lnk_path: &Path, launcher: &Path) -> Result<bool, String> {
            let body = fs::read_to_string(lnk_path).map_err(|e| e.to_string())?;
            Ok(body.starts_with(&format!(
                "target={WINDOWS_SCRIPT_HOST}\nargs=\"{}\"\n",
                launcher.display()
            )))
        }

        fn create_windows_lnk(
            &self,
            lnk_path: &Path,
            target: &Path,
            arguments: &str,
            working_dir: &Path,
            description: &str,
        ) -> Result<(), String> {
            let body = format!(
                "target={}\nargs={}\nwd={}\ndesc={}\n",
                target.display(),
                arguments,
                working_dir.display(),
                description
            );
            fs::write(lnk_path, body).map_err(|e| e.to_string())
        }
    }

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-shortcut-unit-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn linux_shortcut_dry_run_create_and_remove() {
        let root = temp_root("linux");
        let host = FakeShortcutHost {
            platform: Platform::Linux,
            home: root.join("home"),
            eva_bin: PathBuf::from("/usr/local/bin/eva"),
            daemon_bin: PathBuf::from("/usr/local/bin/eva-d"),
            data_dir: root.join("data"),
        };
        let desktop_file = host
            .home
            .join(".local")
            .join("share")
            .join("applications")
            .join("eva.desktop");

        // Dry run creates nothing.
        let dry = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: true,
                remove: false,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(dry, ExitCode::SUCCESS);
        assert!(!desktop_file.exists());

        // Create writes .desktop entry pointing to `eva open --app`.
        let created = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: false,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(created, ExitCode::SUCCESS);
        let text = fs::read_to_string(&desktop_file).unwrap();
        assert!(text.contains("[Desktop Entry]"));
        assert!(text.contains("Exec=\"/usr/local/bin/eva\" open --app"));
        assert!(text.contains("Icon=eva"));

        // Remove deletes it cleanly and is idempotent.
        let removed = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: true,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(removed, ExitCode::SUCCESS);
        assert!(!desktop_file.exists());

        let removed_again = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: true,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(removed_again, ExitCode::SUCCESS);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn macos_shortcut_create_and_remove() {
        let root = temp_root("macos");
        let host = FakeShortcutHost {
            platform: Platform::MacOs,
            home: root.join("home"),
            eva_bin: PathBuf::from("/usr/local/bin/eva"),
            daemon_bin: PathBuf::from("/usr/local/bin/eva-d"),
            data_dir: root.join("data"),
        };
        let cmd_file = host.home.join("Desktop").join("Eva.command");

        let created = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: false,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(created, ExitCode::SUCCESS);
        let text = fs::read_to_string(&cmd_file).unwrap();
        assert!(text.starts_with("#!/bin/sh\n"));
        assert!(text.contains("open --app"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&cmd_file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755);
        }

        let removed = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: true,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(removed, ExitCode::SUCCESS);
        assert!(!cmd_file.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_shortcut_writes_lnk_and_silent_launcher_and_removes_both() {
        let root = temp_root("windows");
        let bundle = root.join("Eva's programs %TEMP%");
        // A temporary path can be relative or contain redundant separators.
        // Force a dot segment even on clean paths and check the exact absolute spelling.
        let profile = "User's data 資料 %TEMP%";
        let expected_dir = std::path::absolute(&root).unwrap().join(profile);
        let host = FakeShortcutHost {
            platform: Platform::Windows,
            home: root.join("home"),
            eva_bin: bundle.join("eva.exe"),
            daemon_bin: bundle.join("eva-d.exe"),
            data_dir: root.join(".").join(profile),
        };
        let lnk_file = host.home.join("Desktop").join("Eva.lnk");
        let vbs_file = expected_dir.join("Eva-launcher.vbs");

        // Dry run creates neither file.
        let dry = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: true,
                remove: false,
            },
            &host,
            true,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(dry, ExitCode::SUCCESS);
        assert!(!lnk_file.exists());
        assert!(!vbs_file.exists());

        // Create writes both the silent launcher and the .lnk shortcut.
        let created = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: false,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(created, ExitCode::SUCCESS);
        assert!(lnk_file.is_file());
        assert!(vbs_file.is_file());

        let bytes = fs::read(&vbs_file).unwrap();
        assert!(bytes.starts_with(&[0xff, 0xfe]));
        let utf16: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let vbs = String::from_utf16(&utf16).unwrap();
        assert!(vbs.contains("shell.Environment(\"PROCESS\")"));
        let (before, after) = vbs
            .split_once("shell.Run \"\"\"%EVA_SHORTCUT_DAEMON%\"\"\", 0, False")
            .unwrap();
        assert!(before.contains(&format!(
            "env(\"EVA_HOME\") = \"{}\"",
            expected_dir.display()
        )));
        assert!(before.contains(&format!(
            "env(\"EVA_SHORTCUT_DAEMON\") = \"{}\"",
            host.daemon_bin.display()
        )));
        assert!(after
            .split_once("shell.Run")
            .unwrap()
            .0
            .contains("env(\"EVA_HOME\") = oldHome"));
        assert!(vbs.contains("http://127.0.0.1:4310/app/"));
        assert!(vbs.contains("--app="));

        let lnk = fs::read_to_string(&lnk_file).unwrap();
        assert!(lnk.contains("wscript.exe"));
        assert!(lnk.contains(&format!("args=\"{}\"", vbs_file.display())));
        assert!(lnk.contains(&format!("wd={}", expected_dir.display())));

        // Remove cleans up both.
        let removed = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: true,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(removed, ExitCode::SUCCESS);
        assert!(!lnk_file.exists());
        assert!(!vbs_file.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_shortcut_preserves_another_launchers_link() {
        let root = temp_root("two-profiles");
        let host = FakeShortcutHost {
            platform: Platform::Windows,
            home: root.join("home"),
            eva_bin: root.join("bin/eva.exe"),
            daemon_bin: root.join("bin/eva-d.exe"),
            data_dir: root.join("new"),
        };
        let primary = host.home.join("Desktop/Eva.lnk");
        let fallback = primary.with_file_name("Eva (new).lnk");
        let launcher = std::path::absolute(&host.data_dir)
            .unwrap()
            .join("Eva-launcher.vbs");
        fs::create_dir_all(primary.parent().unwrap()).unwrap();
        fs::create_dir_all(&host.data_dir).unwrap();
        fs::write(
            host.data_dir.join("eva.toml"),
            "[server]\nbind = '127.0.0.1:4311'\n",
        )
        .unwrap();
        fs::write(&primary, "other launcher").unwrap();

        let run = |dry_run, remove| {
            let args = ShortcutArgs { dry_run, remove };
            let result = run_shortcut_with_host(&args, &host, false, &Style::plain()).unwrap();
            assert_eq!(result, ExitCode::SUCCESS);
        };
        run(true, false);
        assert!(!fallback.exists() && !launcher.exists());
        run(false, false);
        fs::write(
            host.data_dir.join("eva.toml"),
            "[server]\nbind = '127.0.0.1:4312'\n",
        )
        .unwrap();
        run(false, false);
        assert!(fs::read_to_string(&launcher).unwrap().contains("127.0.0.1:4312"));
        assert_eq!(fs::read_dir(primary.parent().unwrap()).unwrap().count(), 2);
        assert!(host.windows_lnk_matches(&fallback, &launcher).unwrap());
        assert_eq!(fs::read_to_string(&primary).unwrap(), "other launcher");

        fs::remove_file(&primary).unwrap();
        run(true, true);
        assert!(fallback.is_file() && launcher.is_file());
        run(false, true);
        assert!(!fallback.exists() && !launcher.exists());

        fs::write(&primary, "other launcher").unwrap();
        fs::write(&fallback, "another launcher").unwrap();
        assert!(windows_shortcut_path(&host, &primary, &launcher).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}

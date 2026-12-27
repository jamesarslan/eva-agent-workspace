//! Create, preview, or remove a desktop shortcut for Eva (`eva shortcut`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use clap::Args;
use eva_setup::{Platform, RealHost, SetupHost};
use serde::{Deserialize, Serialize};

use crate::open_cmd::{read_configured_bind, resolve_app_address};
use crate::setup_cmd::daemon_data_dir;
use crate::{emit_error, out_line, print_json, Style};

#[derive(Args)]
pub(crate) struct ShortcutArgs {
    /// Preview the shortcut path and contents without writing or deleting any files.
    #[arg(long)]
    pub(crate) dry_run: bool,

    /// Remove the Eva desktop shortcut (and any legacy launcher script on Windows).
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
    fn data_dir(&self) -> PathBuf;
    fn windows_lnk_matches(
        &self,
        lnk_path: &Path,
        target: &Path,
        arguments: &str,
    ) -> Result<bool, String>;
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

    // Shell.Application supports Unicode paths cleanly without ANSI code-page loss.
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
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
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

    fn data_dir(&self) -> PathBuf {
        daemon_data_dir(&self.setup_host.home_dir())
    }

    fn windows_lnk_matches(
        &self,
        lnk_path: &Path,
        target: &Path,
        arguments: &str,
    ) -> Result<bool, String> {
        // A link we cannot read must not be overwritten or removed either.
        let output = Self::windows_link_command(
            lnk_path,
            "if ($sc.Path -ine $env:EVA_LINK_TARGET -or $sc.Arguments -ne $env:EVA_LINK_ARGS) { exit 1 }",
        )
        .env("EVA_LINK_TARGET", target)
        .env("EVA_LINK_ARGS", arguments)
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
             $sc.ShowCommand = 7; \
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

fn shortcut_path_for(platform: Platform, home: &Path) -> PathBuf {
    match platform {
        Platform::Linux => home
            .join(".local")
            .join("share")
            .join("applications")
            .join("eva.desktop"),
        Platform::MacOs => home.join("Desktop").join("Eva.command"),
        Platform::Windows => home.join("Desktop").join("Eva.lnk"),
    }
}

/// Where the desktop looks for `Icon=eva`, for the menu entry and for Eva's notifications.
fn linux_icon_path(home: &Path) -> PathBuf {
    home.join(".local/share/icons/hicolor/192x192/apps/eva.png")
}

fn legacy_windows_launcher_path(data_dir: &Path) -> PathBuf {
    data_dir.join("Eva-launcher.vbs")
}

fn sanitize_windows_quoted_arg(path: &Path) -> String {
    let mut clean = path.to_string_lossy().replace('"', "");
    while clean.ends_with('\\') && !(clean.len() <= 3 && clean.ends_with(":\\")) {
        clean.pop();
    }
    clean
}

fn windows_shortcut_args(data_dir: &Path) -> String {
    let home = sanitize_windows_quoted_arg(data_dir);
    format!("open --app --start --home \"{home}\"")
}

fn windows_tray_shortcut_args(data_dir: &Path) -> String {
    let home = sanitize_windows_quoted_arg(data_dir);
    format!("--home \"{home}\"")
}

fn resolve_windows_shortcut_target(eva_bin: &Path, data_dir: &Path) -> (PathBuf, String) {
    if let Some(dir) = eva_bin.parent() {
        let tray_bin = dir.join("eva-tray.exe");
        if tray_bin.is_file() {
            return (tray_bin, windows_tray_shortcut_args(data_dir));
        }
    }
    (eva_bin.to_path_buf(), windows_shortcut_args(data_dir))
}

#[cfg(test)]
fn windows_shortcut_path(
    host: &dyn ShortcutHost,
    primary: &Path,
    data_dir: &Path,
    target: &Path,
    arguments: &str,
) -> Result<PathBuf, String> {
    windows_shortcut_path_matching(host, primary, data_dir, &[(target, arguments)])
}

fn windows_shortcut_path_matching(
    host: &dyn ShortcutHost,
    primary: &Path,
    data_dir: &Path,
    owned_targets: &[(&Path, &str)],
) -> Result<PathBuf, String> {
    // Keep the link discoverable for updates and removal after a port or path change.
    let profile = data_dir
        .file_name()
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
        } else {
            for &(target, arguments) in owned_targets {
                if host.windows_lnk_matches(path, target, arguments)? {
                    return Ok(path.to_path_buf());
                }
            }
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
         Exec=\"{exe}\" open --app --start\n\
         Icon=eva\n\
         Terminal=false\n\
         Categories=Utility;Development;\n"
    )
}

fn macos_command_script(eva_bin: &Path) -> String {
    let exe = eva_bin.display().to_string().replace('"', "\\\"");
    format!("#!/bin/sh\nexec \"{exe}\" open --app\n")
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
    let mut eva_bin = host.eva_bin();
    if platform == Platform::Windows {
        // Explorer's working folder can differ from the shell where the link was made.
        data_dir = std::path::absolute(&data_dir)?;
        eva_bin = std::path::absolute(&eva_bin)?;
    }
    let bind = match read_configured_bind(&data_dir) {
        Ok(b) => b,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let (_, _, url) = match resolve_app_address(&bind) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let legacy_win_args = windows_shortcut_args(&data_dir);
    let (win_target, win_args) = if platform == Platform::Windows {
        resolve_windows_shortcut_target(&eva_bin, &data_dir)
    } else {
        (eva_bin.clone(), legacy_win_args.clone())
    };
    let mut shortcut_path = shortcut_path_for(platform, &home);
    if platform == Platform::Windows {
        let mut owned_targets: Vec<(&Path, &str)> = vec![(win_target.as_path(), win_args.as_str())];
        if win_target != eva_bin {
            // Recognize and upgrade an earlier Eva.lnk created before eva-tray.exe existed.
            owned_targets.push((eva_bin.as_path(), legacy_win_args.as_str()));
        }
        shortcut_path = match windows_shortcut_path_matching(
            host,
            &shortcut_path,
            &data_dir,
            &owned_targets,
        ) {
            Ok(path) => path,
            Err(msg) => return emit_error(&msg, json, 1),
        };
    }
    let legacy_vbs = (platform == Platform::Windows).then(|| legacy_windows_launcher_path(&data_dir));

    if args.remove {
        let shortcut_exists = shortcut_path.exists();
        let launcher_exists = legacy_vbs.as_ref().is_some_and(|p| p.exists());
        let changed = shortcut_exists || launcher_exists;

        if !args.dry_run {
            if platform == Platform::Linux {
                let _ = fs::remove_file(linux_icon_path(&home));
            }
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
            if let Some(lp) = &legacy_vbs {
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

        let reported_legacy = if launcher_exists {
            legacy_vbs.as_ref().map(|p| p.display().to_string())
        } else {
            None
        };
        let output = ShortcutOutput {
            action: "remove".to_string(),
            dry_run: args.dry_run,
            platform: platform_slug(platform).to_string(),
            shortcut_path: shortcut_path.display().to_string(),
            launcher_path: reported_legacy,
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
                    out_line(&format!("Would remove legacy launcher script at {lp}"))?;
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
    let content = match platform {
        Platform::Linux => linux_desktop_entry(&eva_bin),
        Platform::MacOs => macos_command_script(&eva_bin),
        Platform::Windows => format!("\"{}\" {win_args}", win_target.display()),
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
                // Without the picture the entry still works.
                let icon = linux_icon_path(&home);
                let _ = icon.parent().map(fs::create_dir_all);
                let _ = fs::write(&icon, include_bytes!("../../../brand/png/eva-192.png"));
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
                if let Err(msg) = host.create_windows_lnk(
                    &shortcut_path,
                    &win_target,
                    &win_args,
                    &data_dir,
                    "Open Eva in its own window",
                ) {
                    return emit_error(&msg, json, 1);
                }
                if let Some(lp) = &legacy_vbs {
                    if lp.exists() {
                        let _ = fs::remove_file(lp);
                    }
                }
            }
        }
    }

    let output = ShortcutOutput {
        action: "create".to_string(),
        dry_run: args.dry_run,
        platform: platform_slug(platform).to_string(),
        shortcut_path: shortcut_path.display().to_string(),
        launcher_path: None,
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
        out_line(&format!("App URL: {}", output.url))?;
    } else {
        out_line(&style.green(&format!(
            "Created desktop shortcut at {}.",
            output.shortcut_path
        )))?;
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

        fn data_dir(&self) -> PathBuf {
            self.data_dir.clone()
        }

        fn windows_lnk_matches(
            &self,
            lnk_path: &Path,
            target: &Path,
            arguments: &str,
        ) -> Result<bool, String> {
            let body = fs::read_to_string(lnk_path).map_err(|e| e.to_string())?;
            Ok(body.starts_with(&format!(
                "target={}\nargs={arguments}\n",
                target.display()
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
        assert!(text.contains("Exec=\"/usr/local/bin/eva\" open --app --start"));
        assert!(text.contains("Icon=eva"));
        assert!(linux_icon_path(&host.home).is_file());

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
        assert!(!desktop_file.exists() && !linux_icon_path(&host.home).exists());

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
        let expected_eva = std::path::absolute(&bundle).unwrap().join("eva.exe");
        let host = FakeShortcutHost {
            platform: Platform::Windows,
            home: root.join("home"),
            eva_bin: bundle.join("eva.exe"),
            data_dir: root.join(".").join(profile),
        };
        let lnk_file = host.home.join("Desktop").join("Eva.lnk");
        let legacy_vbs = expected_dir.join("Eva-launcher.vbs");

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
        assert!(!legacy_vbs.exists());

        // Create writes only the direct .lnk shortcut pointing to eva.exe (no VBScript).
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
        assert!(!legacy_vbs.exists());

        let lnk = fs::read_to_string(&lnk_file).unwrap();
        assert!(!lnk.contains("wscript.exe"));
        assert!(!lnk.contains("WScript.Shell"));
        assert!(lnk.contains(&format!("target={}", expected_eva.display())));
        assert!(lnk.contains(&format!(
            "args=open --app --start --home \"{}\"",
            expected_dir.display()
        )));
        assert!(lnk.contains(&format!("wd={}", expected_dir.display())));

        // Seed a legacy VBScript file from pre-0.20.0 installs and verify --remove cleans both.
        fs::create_dir_all(&expected_dir).unwrap();
        fs::write(&legacy_vbs, "legacy").unwrap();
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
        assert!(!legacy_vbs.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_shortcut_preserves_another_launchers_link() {
        let root = temp_root("two-profiles");
        let host = FakeShortcutHost {
            platform: Platform::Windows,
            home: root.join("home"),
            eva_bin: root.join("bin/eva.exe"),
            data_dir: root.join("new"),
        };
        let primary = host.home.join("Desktop/Eva.lnk");
        let fallback = primary.with_file_name("Eva (new).lnk");
        let abs_dir = std::path::absolute(&host.data_dir).unwrap();
        let abs_eva = std::path::absolute(&host.eva_bin).unwrap();
        let expected_args = windows_shortcut_args(&abs_dir);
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
        assert!(!fallback.exists());
        run(false, false);
        fs::write(
            host.data_dir.join("eva.toml"),
            "[server]\nbind = '127.0.0.1:4312'\n",
        )
        .unwrap();
        run(false, false);
        assert_eq!(fs::read_dir(primary.parent().unwrap()).unwrap().count(), 2);
        assert!(host
            .windows_lnk_matches(&fallback, &abs_eva, &expected_args)
            .unwrap());
        assert_eq!(fs::read_to_string(&primary).unwrap(), "other launcher");

        fs::remove_file(&primary).unwrap();
        run(true, true);
        assert!(fallback.is_file());
        run(false, true);
        assert!(!fallback.exists());

        fs::write(&primary, "other launcher").unwrap();
        fs::write(&fallback, "another launcher").unwrap();
        assert!(windows_shortcut_path(&host, &primary, &abs_dir, &abs_eva, &expected_args).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_shortcut_targets_sibling_eva_tray_when_present() {
        let root = temp_root("windows-tray");
        let bundle = root.join("bundle");
        fs::create_dir_all(&bundle).unwrap();
        fs::write(bundle.join("eva.exe"), b"").unwrap();
        fs::write(bundle.join("eva-tray.exe"), b"").unwrap();

        let data_dir = root.join("data");
        let expected_dir = std::path::absolute(&data_dir).unwrap();
        let expected_tray = std::path::absolute(&bundle).unwrap().join("eva-tray.exe");
        let host = FakeShortcutHost {
            platform: Platform::Windows,
            home: root.join("home"),
            eva_bin: bundle.join("eva.exe"),
            data_dir,
        };
        let lnk_file = host.home.join("Desktop").join("Eva.lnk");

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
        let lnk = fs::read_to_string(&lnk_file).unwrap();
        assert!(lnk.contains(&format!("target={}", expected_tray.display())));
        assert!(lnk.contains(&format!("args=--home \"{}\"", expected_dir.display())));
        assert!(lnk.contains(&format!("wd={}", expected_dir.display())));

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

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn windows_shortcut_upgrades_existing_eva_cli_lnk_to_eva_tray_in_place() {
        let root = temp_root("windows-tray-upgrade");
        let bundle = root.join("bundle");
        fs::create_dir_all(&bundle).unwrap();
        fs::write(bundle.join("eva.exe"), b"").unwrap();

        let data_dir = root.join("data");
        let expected_dir = std::path::absolute(&data_dir).unwrap();
        let expected_eva = std::path::absolute(&bundle).unwrap().join("eva.exe");
        let expected_tray = std::path::absolute(&bundle).unwrap().join("eva-tray.exe");
        let host = FakeShortcutHost {
            platform: Platform::Windows,
            home: root.join("home"),
            eva_bin: bundle.join("eva.exe"),
            data_dir,
        };
        let lnk_file = host.home.join("Desktop").join("Eva.lnk");

        // 1. Create shortcut before eva-tray.exe exists -> points to eva.exe.
        let initial = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: false,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(initial, ExitCode::SUCCESS);
        assert!(fs::read_to_string(&lnk_file)
            .unwrap()
            .contains(&format!("target={}", expected_eva.display())));

        // 2. Now install sibling eva-tray.exe and re-run shortcut -> upgrades Eva.lnk in place.
        fs::write(bundle.join("eva-tray.exe"), b"").unwrap();
        let upgraded = run_shortcut_with_host(
            &ShortcutArgs {
                dry_run: false,
                remove: false,
            },
            &host,
            false,
            &Style::plain(),
        )
        .unwrap();
        assert_eq!(upgraded, ExitCode::SUCCESS);
        assert_eq!(fs::read_dir(lnk_file.parent().unwrap()).unwrap().count(), 1);
        let lnk = fs::read_to_string(&lnk_file).unwrap();
        assert!(lnk.contains(&format!("target={}", expected_tray.display())));
        assert!(lnk.contains(&format!("args=--home \"{}\"", expected_dir.display())));

        let _ = fs::remove_dir_all(&root);
    }
}

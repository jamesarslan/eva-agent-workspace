//! Browser defaults for Eva's bundled servers on a Linux host.

use super::{Catalog, ServerTemplate};
use std::path::Path;

// Both pinned servers look here for stable Chrome. Never search the project
// directory or PATH for an executable to pass as a browser.
pub(crate) const CHROME: &str = "/opt/google/chrome/chrome";
pub(crate) const CHROMIUM: [&str; 2] = ["/usr/bin/chromium", "/usr/bin/chromium-browser"];

pub(super) fn configure(mut catalog: Catalog, installed: impl Fn(&str) -> bool) -> Catalog {
    let chrome = installed(CHROME);
    let fallback = if chrome {
        None
    } else {
        CHROMIUM.into_iter().find(|path| installed(path))
    };
    for entry in &mut catalog.entries {
        let flag = match entry.id.as_str() {
            "playwright" => "--executable-path",
            "chrome-devtools" => "--executablePath",
            _ => continue,
        };
        let Some(ServerTemplate::Stdio { args, .. }) = &mut entry.server else {
            continue;
        };
        // The MCP environment deliberately omits desktop session variables.
        if !args.iter().any(|arg| arg.starts_with("--headless")) {
            args.push("--headless".into());
        }
        if args.iter().any(|arg| arg.starts_with(flag) || arg == "-e") {
            continue;
        }
        if let Some(path) = fallback {
            args.extend([flag.to_owned(), path.to_owned()]);
        }
        if !chrome {
            if let Some(first) = entry.setup.first_mut() {
                *first = match fallback {
                    Some(path) => format!(
                        "Eva selected {path} on this Linux host. Install Node.js LTS with npm if needed."
                    ),
                    None => "Eva could not find a supported browser. Install stable Chrome or a system Chromium package, plus Node.js LTS with npm, on the Linux host.".into(),
                };
            }
        }
    }
    catalog
}

fn trusted_mode(uid: u32, mode: u32) -> bool {
    uid == 0 && mode & 0o022 == 0 && mode & 0o001 != 0
}

fn packaged_target(candidate: &str, target: &Path) -> bool {
    // Fedora's system launcher is a symlink to chromium-browser.sh. Reject
    // unrelated dispatchers, even those installed under /usr.
    candidate == CHROME
        || (CHROMIUM.contains(&candidate)
            && target.starts_with("/usr")
            && matches!(
                target.file_name().and_then(|s| s.to_str()),
                Some("chromium" | "chromium-browser" | "chromium-browser.sh")
            ))
}

#[cfg(target_os = "linux")]
pub(crate) fn installed(candidate: &str) -> bool {
    use std::os::unix::fs::MetadataExt;

    let path = Path::new(candidate);
    if !path.symlink_metadata().is_ok_and(|m| m.uid() == 0) {
        return false;
    }
    let Ok(target) = path.canonicalize() else {
        return false;
    };
    if !packaged_target(candidate, &target) {
        return false;
    }
    if !target
        .metadata()
        .is_ok_and(|m| m.is_file() && trusted_mode(m.uid(), m.mode()))
    {
        return false;
    }
    // Protect both the launcher directory and the resolved target's parents.
    path.ancestors()
        .skip(1)
        .chain(target.ancestors().skip(1))
        .all(|dir| {
            dir.metadata()
                .is_ok_and(|m| m.is_dir() && trusted_mode(m.uid(), m.mode()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ServiceReach, DEFAULT_CATALOG_JSON};

    fn base() -> Catalog {
        Catalog::from_json_str(DEFAULT_CATALOG_JSON).unwrap()
    }

    #[test]
    fn system_chromium_is_a_fallback_for_both_bundled_servers_only() {
        let unchanged = base();
        for (installed, expected) in [
            (vec![CHROME, CHROMIUM[0], CHROMIUM[1]], None),
            (vec![CHROMIUM[0], CHROMIUM[1]], Some(CHROMIUM[0])),
            (vec![CHROMIUM[1]], Some(CHROMIUM[1])),
            (vec![], None),
        ] {
            let configured = configure(base(), |path| installed.contains(&path));
            for entry in configured.entries() {
                let original = unchanged.get(&entry.id).unwrap();
                let flag = match entry.id.as_str() {
                    "playwright" => "--executable-path",
                    "chrome-devtools" => "--executablePath",
                    _ => {
                        assert_eq!(entry, original);
                        continue;
                    }
                };
                let ServiceReach::Local { mut args, .. } = original.reach(true) else {
                    panic!("expected local browser");
                };
                args.push("--headless".to_owned());
                if let Some(path) = expected {
                    args.extend([flag.to_owned(), path.to_owned()]);
                    assert!(entry.setup[0].contains(path));
                } else if installed.is_empty() {
                    assert!(entry.setup[0].contains("could not find a supported browser"));
                } else {
                    assert_eq!(entry.setup, original.setup);
                }
                let ServiceReach::Local { args: actual, .. } = entry.reach(true) else {
                    panic!("expected local browser");
                };
                assert_eq!(actual, args);
                assert_eq!(entry.runs(true), format!("npx {}", args.join(" ")));
            }
        }
    }

    #[test]
    fn explicit_browser_arguments_and_custom_catalogs_stay_unchanged() {
        let mut custom = base();
        for entry in &mut custom.entries {
            let flag = match entry.id.as_str() {
                "playwright" => "--executable-path",
                "chrome-devtools" => "--executablePath",
                _ => continue,
            };
            let Some(ServerTemplate::Stdio { args, .. }) = &mut entry.server else {
                panic!("expected local browser");
            };
            assert!(!args.iter().any(|arg| arg.starts_with("--headless")));
            args.extend([
                "--headless".to_owned(),
                format!("{flag}=/opt/chrome/chrome"),
            ]);
        }
        let configured = configure(custom.clone(), |path| path == CHROMIUM[0]);
        assert_eq!(configured.entries(), custom.entries());
    }

    #[test]
    fn only_trusted_system_launchers_qualify() {
        assert!(trusted_mode(0, 0o755));
        assert!(trusted_mode(0, 0o555));
        assert!(!trusted_mode(1000, 0o755));
        for mode in [0o644, 0o700, 0o757, 0o775, 0o777] {
            assert!(!trusted_mode(0, mode));
        }
        assert!(packaged_target(CHROMIUM[0], Path::new(CHROMIUM[0])));
        assert!(packaged_target(
            CHROMIUM[1],
            Path::new("/usr/lib64/chromium-browser/chromium-browser.sh")
        ));
        assert!(!packaged_target("./chromium", Path::new(CHROMIUM[0])));
        assert!(!packaged_target(CHROMIUM[0], Path::new("/usr/bin/snap")));
        assert!(!packaged_target(CHROMIUM[1], Path::new("/tmp/chromium")));
    }
}

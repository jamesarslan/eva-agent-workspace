//! Optional private browser shared by the two bundled browser adapters.
//! Installation and per-account selection are independent of permission grants.
use super::{
    install, AdapterState, Error, Package, PluginStore, ProgramLookup, ServiceEntry, Vault,
};
use crate::AccountRecord;
use serde::{Deserialize, Serialize};
use std::path::Path;

mod files;
pub(super) use files::{intact, platform, verify};
#[cfg(test)]
mod tests;

pub(super) const PIN: &str = "159.0.8154.6";
pub(crate) const UNAVAILABLE: &str = "The selected headless browser is missing or damaged. Open Plugins to repair it or choose the system browser.";
const UNSUPPORTED: &str = "The private browser needs a supported Mac or Linux host, or x64 Windows. Use a system browser on this host.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserSetup {
    pub supported: bool,
    pub installed: bool,
    pub damaged: bool,
    /// Detection at known locations only. A successful launch requires a live test.
    pub system: Option<String>,
    pub version: String,
    /// Only needed to install or repair. The browser adapters still need Node.
    pub missing_launcher: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BrowserAction {
    Install,
    Use,
    Repair,
    System,
}

fn browser_service(id: &str) -> bool {
    matches!(id, "playwright" | "chrome-devtools")
}

impl AccountRecord {
    pub(crate) fn check_browser(&self, service: &str, expected: bool) -> Result<(), Error> {
        if self.service != service || self.managed_browser != expected {
            return Err(Error::conflict(
                "This browser selection changed. Refresh Plugins and retry.",
            ));
        }
        Ok(())
    }
}

fn system_browser() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        use crate::catalog::linux_browsers::{installed, CHROME, CHROMIUM};
        if installed(CHROME) {
            return Some("chrome".into());
        }
        if CHROMIUM.into_iter().any(installed) {
            return Some("chromium".into());
        }
    }
    #[cfg(target_os = "macos")]
    if crate::PathLookup.exists("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") {
        return Some("chrome".into());
    }
    #[cfg(windows)]
    for root in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(std::path::PathBuf::from)
    {
        if root.is_absolute() && root.join("Google/Chrome/Application/chrome.exe").is_file() {
            return Some("chrome".into());
        }
    }
    None
}

fn package() -> Option<Package> {
    let (_, checksum) = files::platform()?;
    Some(Package {
        pin: PIN,
        lock: checksum,
        cli: if cfg!(windows) {
            "shell/chrome-headless-shell.exe"
        } else {
            "shell/chrome-headless-shell"
        },
    })
}

impl<V: Vault> PluginStore<V> {
    pub fn browser_setup(
        &self,
        entry: &ServiceEntry,
        programs: &dyn ProgramLookup,
    ) -> Option<BrowserSetup> {
        if !browser_service(&entry.id) {
            return None;
        }
        let p = package();
        let installed = p
            .as_ref()
            .and_then(|p| p.installed(self.data_dir()))
            .is_some();
        let damaged = !installed
            && p.as_ref().is_some_and(|p| {
                p.folder(self.data_dir())
                    .join("active")
                    .symlink_metadata()
                    .is_ok()
            });
        Some(BrowserSetup {
            supported: p.is_some(),
            installed,
            damaged,
            system: system_browser(),
            version: PIN.into(),
            missing_launcher: ["node", "npm"]
                .into_iter()
                .find(|s| !programs.exists(s))
                .map(str::to_owned),
        })
    }

    pub(crate) fn browser_available(&self, entry: &ServiceEntry) -> bool {
        browser_service(&entry.id)
            && self.adapter_state(entry).installed()
            && package()
                .and_then(|p| p.installed(self.data_dir()))
                .is_some()
    }

    /// The caller must provide an exact saved account and its last seen choice.
    /// No install path, executable or browser flag is accepted from a client.
    pub fn choose_browser(
        &self,
        id: &str,
        service: &str,
        expected: bool,
        action: BrowserAction,
    ) -> Result<bool, Error> {
        self.change_browser(id, service, expected, action, &install::System)
    }

    fn change_browser(
        &self,
        id: &str,
        service: &str,
        expected: bool,
        action: BrowserAction,
        installer: &dyn install::Installer,
    ) -> Result<bool, Error> {
        let entry = self
            .catalog()
            .get(service)
            .filter(|e| browser_service(&e.id))
            .ok_or_else(|| Error::validation("Choose a Playwright or Chrome DevTools account."))?;
        let verify = || {
            let accounts = self.load_accounts()?;
            crate::store::find_account(&accounts, id)?.check_browser(service, expected)
        };
        verify()?;
        if action == BrowserAction::System {
            self.select_browser(id, service, expected, false)?;
            return Ok(package()
                .and_then(|p| p.installed(self.data_dir()))
                .is_some());
        }
        let package = package().ok_or_else(|| Error::validation(UNSUPPORTED))?;
        if !self.adapter_state(entry).installed() {
            return Err(Error::validation(
                "Install this account’s adapter in Plugins before choosing the headless browser.",
            ));
        }
        if action != BrowserAction::Use {
            if action == BrowserAction::Install
                && package.installed(self.data_dir()).is_none()
                && package
                    .folder(self.data_dir())
                    .join("active")
                    .symlink_metadata()
                    .is_ok()
            {
                return Err(Error::validation(UNAVAILABLE));
            }
            install::publish(
                &package,
                self.data_dir(),
                installer,
                action == BrowserAction::Repair,
                verify,
            )?;
        }
        if !self.browser_available(entry) {
            return Err(Error::validation(UNAVAILABLE));
        }
        self.select_browser(id, service, expected, true)?;
        Ok(true)
    }
}

/// Apply only to the standard isolated launch. Never reuse an installed profile,
/// alter a custom executable override, or fall back after an explicit selection.
pub(super) fn configure(
    adapter: &AdapterState<'_>,
    args: &mut Vec<String>,
    home: &Path,
) -> Result<(), Error> {
    let id = adapter.entry.id.as_str();
    if !browser_service(id) || !adapter.installed() || !args.iter().any(|a| a == "--isolated") {
        return Err(Error::missing_program(UNAVAILABLE));
    }
    let browser = package()
        .and_then(|p| p.installed(home))
        .ok_or_else(|| Error::missing_program(UNAVAILABLE))?;
    let flag = if id == "playwright" {
        "--executable-path"
    } else {
        "--executablePath"
    };
    // Linux may already have the catalogue's system Chromium fallback.
    #[cfg(target_os = "linux")]
    if args.len() >= 2
        && args[args.len() - 2] == flag
        && crate::catalog::linux_browsers::CHROMIUM.contains(&args[args.len() - 1].as_str())
    {
        args.truncate(args.len() - 2);
    }
    if args.iter().skip(2).any(|a| {
        !matches!(
            a.as_str(),
            "--isolated" | "--headless" | "--no-usage-statistics" | "--no-performance-crux"
        )
    }) {
        return Err(Error::validation(
            "The private browser requires the standard isolated browser adapter settings.",
        ));
    }
    if !args.iter().any(|a| a == "--headless") {
        args.push("--headless".into());
    }
    args.extend([flag.into(), browser.to_string_lossy().into_owned()]);
    Ok(())
}

//! Optional private browser shared by the two bundled browser adapters.
//! Installation and per-account selection are independent of permission grants.
use super::{install, AdapterState, Error, Package, PluginStore, ServiceEntry, Vault};
use crate::AccountRecord;
use serde::{Deserialize, Serialize};
use std::path::Path;

mod files;
use files::{chrome, release};
pub(super) use files::{intact, verify, Build, Release, SHELL};
#[cfg(test)]
pub(super) use files::CHROME;
#[cfg(test)]
pub(super) mod tests;

pub(super) const PIN: &str = "159.0.8154.6";
/// The same version of Google Chrome for Testing, the app with windows.
pub(super) const CHROME_PIN: &str = "chrome@159.0.8154.6";
pub(crate) const UNAVAILABLE: &str = if cfg!(target_os = "macos") {
    super::headless::NEEDED
} else {
    "The selected headless browser is missing or damaged. Repair it or choose the system browser in Plugins, or run `eva batteries install browser`."
};
const NO_CHOICE: &str = "On a Mac this plugin always works in Eva's small browser, so that your own Chrome stays free.";
pub(super) const UNSUPPORTED: &str = "The private browser needs a supported Mac or Linux host, or x64 Windows. Use a system browser on this host.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserSetup {
    pub supported: bool,
    pub installed: bool,
    pub damaged: bool,
    /// Detection at known locations only. A successful launch requires a live test.
    pub system: Option<String>,
    pub version: String,
    /// The size of the download.
    pub megabytes: u64,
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

/// On a Mac a plugin never starts the browser the person uses, whatever its account says.
pub(crate) fn always_own(service: &str) -> bool {
    cfg!(target_os = "macos") && browser_service(service)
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

/// The installed browser a plugin may start. A Mac has none.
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

/// What Google publishes for this computer under one of the two pins.
pub(super) fn release_of(pin: &str) -> Option<Release> {
    match pin {
        PIN => release(),
        CHROME_PIN => chrome(),
        _ => None,
    }
}

fn package_of(pin: &'static str) -> Option<Package> {
    let release = release_of(pin)?;
    Some(Package {
        pin,
        lock: release.files,
        cli: release.build.cli,
        megabytes: Some(release.bytes / (1024 * 1024)),
    })
}

/// The small browser without a window.
pub(super) fn package() -> Option<Package> {
    package_of(PIN)
}

/// Google Chrome for Testing, on a Mac.
pub(super) fn chrome_package() -> Option<Package> {
    package_of(CHROME_PIN)
}

/// What is here of one of the two.
pub(super) fn setup_of(package: Option<Package>, home: &Path) -> super::headless::Setup {
    let installed = package.as_ref().is_some_and(|p| p.installed(home).is_some());
    let started = package.as_ref().is_some_and(|p| p.folder(home).join("active").symlink_metadata().is_ok());
    super::headless::Setup {
        supported: package.is_some(),
        installed,
        damaged: started && !installed,
        version: PIN,
        megabytes: package.and_then(|p| p.megabytes).unwrap_or(0),
    }
}

impl<V: Vault> PluginStore<V> {
    pub fn browser_setup(&self, entry: &ServiceEntry) -> Option<BrowserSetup> {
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
            megabytes: p.and_then(|p| p.megabytes).unwrap_or(0),
        })
    }

    pub(crate) fn browser_available(&self, entry: &ServiceEntry) -> bool {
        browser_service(&entry.id)
            && (self.adapter_state(entry).installed() || always_own(&entry.id))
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
        if action == BrowserAction::System && always_own(service) {
            return Err(Error::validation(NO_CHOICE));
        }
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
                &super::Progress::default(),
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
    let known = adapter.installed() || always_own(id);
    if !browser_service(id) || !known || !args.iter().any(|a| a == "--isolated") {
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

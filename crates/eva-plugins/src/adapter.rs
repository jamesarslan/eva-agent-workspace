//! Optional owner-requested installations. Reading an account, testing it or
//! starting a tool only checks for the exact shipped adapter in this Eva home.

use crate::{Error, PluginStore, ProgramLookup, ServerTemplate, ServiceEntry, Vault};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) mod browser;
pub mod desktop;
pub mod headless;
mod install;
mod progress;
pub mod sign_in_browser;
pub use progress::{stop_installations, Installing, Progress, Step};
#[cfg(windows)]
pub(crate) use install::npm_available;
#[cfg(test)]
mod tests;

const BLENDER: &str = "git+https://projects.blender.org/lab/blender_mcp.git@2cea8d566dde07fbac28a61d698909d69724e853#subdirectory=mcp";
const BUILD: &str = "setuptools==84.2.1\n";
pub(crate) const FIRECRAWL: &str = "0.1.1";
const PLAYWRIGHT_LOCK: &str = include_str!("../assets/adapters/playwright.lock.json");
const FIRECRAWL_SUPPORTED: bool = cfg!(all(
    any(target_os = "linux", target_os = "macos"),
    any(target_arch = "aarch64", target_arch = "x86_64")
));
const FIRECRAWL_UNSUPPORTED: &str =
    "Firecrawl Local needs a Mac or Linux host using x86-64 or ARM64. Choose a hosted reader on this computer.";
pub(crate) const STILL_USED: &str = "It could not be removed. Close the chats that use it and check access to Eva’s data folder.";
const FIRECRAWL_MISSING: &str =
    "Open Plugins and choose Install & Connect for Firecrawl Local on the computer running Eva.";

// The pinned cryptography package has no Intel Mac wheel. PyYAML's native
// Windows ARM64 wheels start at Python 3.12. Keep source builds disabled.
pub(crate) const MANAGED_BLENDER: bool = !cfg!(all(target_os = "macos", target_arch = "x86_64"));
pub(crate) const WINDOWS_ARM: bool = cfg!(all(windows, target_arch = "aarch64"));

struct Package {
    pin: &'static str,
    lock: &'static str,
    cli: &'static str,
    /// What the installed files take, or the size of a single download, where Eva knows it.
    megabytes: Option<u64>,
}

impl Package {
    fn firecrawl() -> Self {
        Self {
            pin: FIRECRAWL,
            // The release includes Cargo.lock. Its hash identifies this build.
            lock: "85fad694d1bbdf08fa2ebe1371a9b8072c017243da4eaeef688aa6e509168162",
            cli: "bin/firecrawl-local",
            megabytes: None,
        }
    }

    // No command, URL, path or package name ever comes from the request.
    fn for_entry(entry: &ServiceEntry) -> Option<Self> {
        let Some(ServerTemplate::Stdio { command, args, .. }) = &entry.server else {
            return None;
        };
        let package = match entry.id.as_str() {
            "firecrawl-local" if FIRECRAWL_SUPPORTED && entry.version == FIRECRAWL => Self::firecrawl(),
            "playwright" => Self {
                pin: "@playwright/mcp@0.0.86",
                lock: PLAYWRIGHT_LOCK,
                cli: "node_modules/@playwright/mcp/cli.js",
                megabytes: None,
            },
            // Both use the same pinned server. They differ only in how it finds Chrome.
            "chrome-devtools" | crate::my_chrome::SERVICE => Self {
                pin: "chrome-devtools-mcp@1.13.0",
                lock: include_str!("../assets/adapters/chrome-devtools.lock.json"),
                cli: "node_modules/chrome-devtools-mcp/out/Default/gen/src/bin/chrome-devtools-mcp.js",
                megabytes: None,
            },
            "blender" if MANAGED_BLENDER => Self {
                pin: BLENDER,
                lock: include_str!("../assets/adapters/blender-constraints.txt"),
                cli: if cfg!(windows) { "bin/blender-mcp.exe" } else { "bin/blender-mcp" },
                megabytes: None,
            },
            _ => return None,
        };
        let matches = if package.pin == FIRECRAWL {
            command == "eva" && args == &["mcp", "firecrawl-local"]
        } else if package.pin == BLENDER {
            command == "uvx" && args == &["--from", BLENDER, "blender-mcp"]
        } else {
            command == "npx" && args.starts_with(&["-y".into(), package.pin.into()])
        };
        matches.then_some(package)
    }

    fn folder(&self, home: &Path) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(self.pin);
        hash.update(self.lock);
        if self.pin == BLENDER {
            hash.update(BUILD);
        }
        let key = format!("{:x}", hash.finalize());
        home.join("plugin-adapters").join(&key[..16])
    }

    fn active_id(root: &Path) -> Option<String> {
        let marker = root.join("active");
        let meta = fs::symlink_metadata(&marker).ok()?;
        if !meta.is_file() || meta.len() != 16 {
            return None;
        }
        let id = fs::read_to_string(marker).ok()?;
        if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(id)
    }

    /// Take the installed copy away, with nothing else in Eva's data folder. Says whether it is gone.
    fn retire(&self, home: &Path) -> bool {
        let root = self.folder(home);
        if ![home.join("plugin-adapters"), root.clone()].iter().all(|dir| dir.symlink_metadata().is_ok_and(|m| m.is_dir())) {
            return false;
        }
        let Ok(lock) = fs::OpenOptions::new().write(true).open(root.join("install.lock")) else { return false };
        let (Ok(_lease), Some(active)) = (install::lock_adapter(lock), Self::active_id(&root)) else { return false };
        install::prune(&root, "", None);
        root.join(active).symlink_metadata().is_err() && fs::remove_file(root.join("active")).is_ok()
    }

    fn installed(&self, home: &Path) -> Option<PathBuf> {
        // uv records absolute paths in its scripts. Publish a short directory
        // identifier atomically rather than moving the installed environment.
        let root = self.folder(&std::path::absolute(home).ok()?);
        let checked = [FIRECRAWL, browser::PIN, browser::CHROME_PIN, desktop::PIN].contains(&self.pin);
        if checked
            && (!root.symlink_metadata().ok()?.is_dir()
                || !root.parent()?.symlink_metadata().ok()?.is_dir())
        {
            return None;
        }
        let dir = root.join(Self::active_id(&root)?);
        self.binary_in(&dir)
    }

    fn binary_in(&self, dir: &Path) -> Option<PathBuf> {
        if !fs::symlink_metadata(dir).ok()?.is_dir() {
            return None;
        }
        let binary = dir.join(self.cli);
        if [browser::PIN, browser::CHROME_PIN].contains(&self.pin)
            && !browser::release_of(self.pin).is_some_and(|release| browser::intact(dir, release.build, release.files))
        {
            return None;
        }
        if self.pin == desktop::PIN && !desktop::intact(dir) {
            return None;
        }
        if self.pin == FIRECRAWL {
            if !fs::symlink_metadata(dir.join("bin")).ok()?.is_dir()
                || !fs::symlink_metadata(&binary).ok()?.is_file()
            {
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = binary.metadata().ok()?.permissions().mode();
                if mode & 0o100 == 0 || mode & 0o022 != 0 {
                    return None;
                }
            }
        }
        if self.pin == BLENDER {
            let interpreter = if cfg!(windows) {
                "Scripts/python.exe"
            } else {
                "bin/python"
            };
            if !dir.join("tools/blender-mcp").join(interpreter).is_file() {
                return None;
            }
        }
        let meta = binary.metadata().ok()?;
        (meta.is_file() && meta.len() > 0).then_some(binary)
    }
}

pub(crate) fn firecrawl_program(home: &Path) -> Option<PathBuf> {
    FIRECRAWL_SUPPORTED.then(|| Package::firecrawl().installed(home))?
}

/// Read-only availability for an individual service in an Eva home.
pub struct AdapterState<'a> {
    entry: &'a ServiceEntry,
    installable: bool,
    binary: Option<PathBuf>,
    damaged: bool,
}

impl<'a> AdapterState<'a> {
    pub fn installable(&self) -> bool {
        self.installable
    }

    pub fn installed(&self) -> bool {
        self.binary.is_some()
    }

    // Never switch back to a package manager on a damaged managed installation.
    pub(crate) fn issue(&self) -> Option<String> {
        if self.entry.id == "firecrawl-local" && !self.installed() && !self.damaged {
            return Some(
                if self.installable {
                    FIRECRAWL_MISSING
                } else {
                    FIRECRAWL_UNSUPPORTED
                }
                .into(),
            );
        }
        self.damaged.then(|| {
            format!(
                "The installed {} adapter is incomplete. Install it again in Plugins or with `eva batteries`.",
                self.entry.label
            )
        })
    }

    /// Omit the full executable path from setup reports sent to the browser.
    pub fn launcher(&self) -> Option<&'a str> {
        if self.entry.id == "firecrawl-local" {
            return self.installable.then_some(if self.installed() {
                "firecrawl-local"
            } else {
                "cargo"
            });
        }
        if self.installed() {
            Some(if self.entry.id == "blender" {
                "blender-mcp"
            } else {
                "node"
            })
        } else if let Some(ServerTemplate::Stdio { command, .. }) = &self.entry.server {
            Some(command)
        } else {
            None
        }
    }

    pub fn missing_launcher(&self, programs: &dyn ProgramLookup) -> Option<&'a str> {
        if self.entry.id == "firecrawl-local" {
            if !self.installable {
                return Some("unsupported");
            }
            if self.installed() {
                return (!programs.exists(&crate::catalog::bundled_command("eva")))
                    .then_some("eva");
            }
        }
        if self.installed() {
            (self.entry.id != "blender" && !programs.exists("node")).then_some("node")
        } else {
            self.entry.missing_launcher(programs)
        }
    }

    pub(crate) fn configure(
        &self,
        command: &mut String,
        args: &mut Vec<String>,
        env: &mut std::collections::BTreeMap<String, String>,
        home: &Path,
        managed_browser: bool,
    ) -> Result<(), Error> {
        if managed_browser {
            browser::configure(self, args, home)?;
        }
        if self.entry.id == "eva-browser" {
            // Eva's own checks look there for the small browser.
            env.insert("EVA_HOME".into(), home.to_string_lossy().into_owned());
        }
        if self.entry.id == "playwright" {
            // Keep page snapshots and other automatic browser files out of the project folder.
            let out = std::path::absolute(home).unwrap_or_else(|_| home.to_path_buf()).join("playwright-output");
            env.entry("PLAYWRIGHT_MCP_OUTPUT_DIR".into()).or_insert_with(|| out.to_string_lossy().into_owned());
        }
        if let Some(binary) = &self.binary {
            if self.entry.id == "firecrawl-local" {
                // Only the bundled reader receives the host's data directory.
                // The downloaded command is launched separately with no inherited environment.
                env.insert("EVA_HOME".into(), home.to_string_lossy().into_owned());
                return Ok(());
            }
            let path = binary.to_string_lossy().into_owned();
            if self.entry.id == "blender" {
                *command = path;
                args.drain(..3);
            } else {
                *command = "node".into();
                // Preserve browser isolation, Linux executable selection, privacy
                // flags and any later options from the shipped template.
                args.splice(..2, [path]);
            }
        }
        Ok(())
    }
}

impl<V: Vault> PluginStore<V> {
    pub fn adapter_state<'a>(&self, entry: &'a ServiceEntry) -> AdapterState<'a> {
        let package = Package::for_entry(entry);
        let binary = package.as_ref().and_then(|p| p.installed(self.data_dir()));
        let damaged = binary.is_none()
            && package.as_ref().is_some_and(|p| {
                p.folder(self.data_dir())
                    .join("active")
                    .symlink_metadata()
                    .is_ok()
            });
        AdapterState {
            entry,
            installable: package.is_some(),
            binary,
            damaged,
        }
    }

    /// Install only one of the embedded package pins, before creating an account.
    /// This does not read the vault, edit accounts or grant access.
    pub fn install_adapter(&self, service: &str) -> Result<(), Error> {
        self.prepare_adapter(service, None, false, &install::System)
    }

    /// Install for a saved account, or explicitly replace a matching installation.
    /// The account and all grants remain untouched, even during a repair.
    pub fn install_account_adapter(
        &self,
        id: &str,
        service: &str,
        repair: bool,
    ) -> Result<(), Error> {
        self.prepare_adapter(service, Some(id), repair, &install::System)
    }

    /// Take the installed adapter of this service away. Its accounts stay.
    pub fn remove_adapter(&self, service: &str) -> Result<(), Error> {
        let package = self.catalog().get(service).and_then(Package::for_entry);
        let package = package.ok_or_else(|| Error::validation("This plugin has no installable adapter."))?;
        package.retire(self.data_dir()).then_some(()).ok_or_else(|| Error::validation(STILL_USED))
    }

    fn prepare_adapter(
        &self,
        service: &str,
        id: Option<&str>,
        repair: bool,
        installer: &dyn install::Installer,
    ) -> Result<(), Error> {
        let verify = || {
            if let Some(id) = id {
                let accounts = self.load_accounts()?;
                if crate::store::find_account(&accounts, id)?.service != service {
                    return Err(Error::conflict(
                        "That account does not match the selected plugin. Refresh and retry.",
                    ));
                }
            }
            Ok(())
        };
        verify()?;
        let package = self
            .catalog()
            .get(service)
            .and_then(Package::for_entry)
            .ok_or_else(|| Error::validation("This plugin has no installable adapter."))?;
        install::publish(&package, self.data_dir(), installer, repair, &Progress::default(), verify)
    }
}

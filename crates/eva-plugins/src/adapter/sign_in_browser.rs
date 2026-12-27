//! Google Chrome for Testing, for the window in which a person signs in for an agent on a Mac.
//!
//! macOS sends a clicked link to an app that is open. While an agent's window is an ordinary Chrome
//! and the person's own is closed, their links would open in the agent's window. Google Chrome for
//! Testing is an app of its own for macOS, so no link lands there. It lies in Eva's data folder, and
//! Eva gets it only after the person's yes.
use super::headless::Setup;
use super::{browser, install, Error, Progress};
use std::path::{Path, PathBuf};

pub const UNSUPPORTED: &str = "Only a Mac needs a browser of its own for signing in.";

pub fn setup(home: &Path) -> Setup {
    browser::setup_of(browser::chrome_package(), home)
}

/// The installed program in this data folder. Looking never downloads anything.
pub fn program(home: &Path) -> Option<PathBuf> {
    browser::chrome_package()?.installed(home)
}

/// Get it, or replace a damaged copy. Call this only after the person's yes.
pub fn install(home: &Path, progress: &Progress) -> Result<(), Error> {
    let package = browser::chrome_package().ok_or_else(|| Error::validation(UNSUPPORTED))?;
    install::publish(&package, home, &install::System, false, progress, || Ok(()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_mac_gets_a_browser_for_signing_in_and_looking_downloads_nothing() {
        let home = tempfile::tempdir().unwrap();
        let now = setup(home.path());
        assert_eq!(now.supported, cfg!(target_os = "macos"));
        assert!(!now.installed && !now.damaged && program(home.path()).is_none());
        assert_eq!(now.supported, now.megabytes > 180);
        assert_eq!(home.path().read_dir().unwrap().count(), 0);
        if !now.supported {
            assert_eq!(install(home.path(), &Progress::default()).unwrap_err().to_string(), UNSUPPORTED);
            return;
        }
        // It lies beside the small browser, and neither counts as the other.
        browser::tests::small_browser(home.path());
        assert!(program(home.path()).is_none());
        browser::tests::chrome(home.path());
        assert!(setup(home.path()).installed);
        assert_ne!(program(home.path()), crate::headless::program(home.path()));
        // A file that is gone makes a damaged copy, which is never started.
        std::fs::remove_file(program(home.path()).unwrap()).unwrap();
        assert!(setup(home.path()).damaged && program(home.path()).is_none());
        assert!(crate::headless::program(home.path()).is_some());
    }
}

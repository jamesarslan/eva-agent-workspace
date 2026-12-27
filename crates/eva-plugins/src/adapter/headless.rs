//! The small browser Eva works with when nobody has to see a window: Google's
//! chrome-headless-shell. macOS counts an app as open when any copy of its program runs, also one
//! without a window: a click on a link would go there and open nothing. This program is no app, so
//! on a Mac it is the only one that works out of sight. An agent's private browser, Eva's browser
//! checks and two plugins share one copy.
use super::{browser, install, Error, Progress};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Setup {
    /// Google publishes one for this computer.
    pub supported: bool,
    pub installed: bool,
    /// It was installed and a file is missing or was changed.
    pub damaged: bool,
    pub version: &'static str,
    /// The size of the download.
    pub megabytes: u64,
}

/// The row under Health and in `eva doctor`.
pub const ROW: &str = "small-browser";
pub const TITLE: &str = "Browser of your agents";
/// Said to an agent, a routine or a plugin that needs it on a Mac before it is there.
pub const NEEDED: &str = "This needs Eva's small browser, which is not on this Mac yet. The person gets it with one press under Settings, Health checks, or with `eva doctor small-browser --fix`. Eva never uses their own Chrome for this.";

impl Setup {
    /// Whether all is well, what there is to say and what to do. None where Google publishes none.
    pub fn health(&self) -> Option<(bool, &'static str, String)> {
        if !self.supported {
            return None;
        }
        let fix = || format!("Get it from Google, {} MB, once.", self.megabytes);
        Some(match (self.installed, self.damaged) {
            (true, _) => (true, "Your agents use a small browser of their own and leave your Chrome alone.", String::new()),
            (_, true) => (false, "A file of Eva's small browser is missing or was changed.", fix()),
            _ => (false, "Your agents need a small browser of their own to open websites. Eva never uses your Chrome for that.", fix()),
        })
    }
}

pub fn setup(home: &Path) -> Setup {
    browser::setup_of(browser::package(), home)
}

/// The installed program in this data folder. Looking never downloads anything.
pub fn program(home: &Path) -> Option<PathBuf> {
    browser::package()?.installed(home)
}

/// OMP brings a browser of its own. When it cannot get that one on a Mac, it starts the person's
/// Chrome without a window. A run of OMP that Eva starts gets the small browser once that is there,
/// unless the person chose another program.
pub fn for_omp(home: &Path, omp: &mut Command) {
    const CHOICE: &str = "PUPPETEER_EXECUTABLE_PATH";
    if !cfg!(target_os = "macos") || std::env::var_os(CHOICE).is_some() {
        return;
    }
    if let Some(program) = program(home) {
        omp.env(CHOICE, program);
    }
}

/// The same for a session of Work. There the person can ask OMP for a window too, and the small
/// browser has none, so an OMP that has its own browser already keeps it. That one is an app of its
/// own for macOS. `person` is the person's home folder.
pub fn for_omp_work(home: &Path, person: Option<&Path>, omp: &mut Command) {
    let own = person.map(|person| person.join(".omp").join("puppeteer").join("chrome"));
    if !own.is_some_and(|own| own.read_dir().is_ok_and(|mut found| found.next().is_some())) {
        for_omp(home, omp);
    }
}

/// Get it, or replace a damaged copy. Call this only after the person's yes.
pub fn install(home: &Path, progress: &Progress) -> Result<(), Error> {
    let package = browser::package().ok_or_else(|| Error::validation(browser::UNSUPPORTED))?;
    install::publish(&package, home, &install::System, false, progress, || Ok(()))
}

/// Take the installed copy away. Nothing else is touched.
pub fn remove(home: &Path) -> Result<(), Error> {
    let gone = browser::package().is_some_and(|package| package.retire(home));
    gone.then_some(()).ok_or_else(|| Error::validation(super::STILL_USED))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_for_the_small_browser_downloads_nothing() {
        let home = tempfile::tempdir().unwrap();
        let now = setup(home.path());
        assert!(!now.installed && !now.damaged);
        assert_eq!(program(home.path()), None);
        assert_eq!(home.path().read_dir().unwrap().count(), 0);
        assert_eq!(now.supported, now.megabytes > 90);
        let Some(package) = browser::package() else { return };
        // A marker without its files is a damaged copy, and it is never started.
        std::fs::create_dir_all(package.folder(home.path())).unwrap();
        std::fs::write(package.folder(home.path()).join("active"), "0123456789abcdef").unwrap();
        assert!(setup(home.path()).damaged);
        assert_eq!(program(home.path()), None);
    }
}

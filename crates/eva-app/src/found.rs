//! The Eva that is on this Mac already. The app uses her and never puts a second one beside her.
use std::cmp::Ordering;
use std::io;
use std::path::{Path, PathBuf};

use eva_setup::{autostart_status_for, AutostartStatus, CommandOutput, Platform, RealHost, SetupHost, CONFIG_FILE_NAME};

use crate::home::{self, Address, APP_ID};
use crate::VERSION;

/// This Mac. A copy for tests gets a home folder of its own inside its data folder and never
/// reaches launchd, so trying it changes nothing for the person who works here.
pub struct Mac {
    test_home: Option<PathBuf>,
}

impl Mac {
    pub fn for_app(app_id: &str, data: &Path) -> Self {
        Self { test_home: (app_id != APP_ID).then(|| data.join("test-home")) }
    }

    pub fn is_test(&self) -> bool {
        self.test_home.is_some()
    }
}

impl SetupHost for Mac {
    fn platform(&self) -> Platform { Platform::current() }
    fn home_dir(&self) -> PathBuf { self.test_home.clone().unwrap_or_else(|| RealHost.home_dir()) }
    fn exists(&self, path: &Path) -> bool { RealHost.exists(path) }
    fn is_dir(&self, path: &Path) -> bool { RealHost.is_dir(path) }
    fn read_to_string(&self, path: &Path) -> io::Result<String> { RealHost.read_to_string(path) }
    fn create_dir_all(&self, path: &Path, owner_only: bool) -> io::Result<()> { RealHost.create_dir_all(path, owner_only) }
    fn write_file(&self, path: &Path, content: &str, owner_only: bool) -> io::Result<()> { RealHost.write_file(path, content, owner_only) }
    fn remove_file(&self, path: &Path) -> io::Result<()> { RealHost.remove_file(path) }
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> { RealHost.remove_dir_all(path) }
    fn path_mode(&self, path: &Path) -> io::Result<Option<u32>> { RealHost.path_mode(path) }
    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> { RealHost.set_mode(path, mode) }
    fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        if self.is_test() && program == "launchctl" {
            return Ok(CommandOutput::ok());
        }
        RealHost.run_command(program, args)
    }
    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> { RealHost.random_bytes(buf) }
    fn is_port_free(&self, host: &str, port: u16) -> bool { RealHost.is_port_free(host, port) }
    fn scan_endpoints(&self) -> eva_endpoints::ScanResult { RealHost.scan_endpoints() }
    fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError> { RealHost.run_doctor() }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The data folder has settings, so Eva was set up here before.
    pub data: bool,
    /// The program that starts when the person signs in, for this data folder.
    pub service: Option<PathBuf>,
    /// The programs that the person types in the terminal, when they are real files and no links
    /// into this app.
    pub terminal: Option<PathBuf>,
    pub running: Option<String>,
}

/// How the Eva that is there fits this app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fit {
    Same,
    /// Her programs are older. `Some` holds the folder in which the app can replace them.
    Older(String, Option<PathBuf>),
    Newer(String),
}

impl Found {
    pub fn look(host: &dyn SetupHost, data: &Path, address: &Address, own: &Path) -> Self {
        let terminal = host.home_dir().join(".local/bin/eva-d");
        let inside = |path: &Path| path.canonicalize().is_ok_and(|real| real.starts_with(own));
        let known = host.exists(&data.join(CONFIG_FILE_NAME));
        Self {
            data: known,
            service: match autostart_status_for(host, data) {
                AutostartStatus::Owned { daemon_bin, .. } => daemon_bin,
                _ => None,
            },
            terminal: (host.exists(&terminal) && !inside(&terminal)).then_some(terminal),
            // Without settings there is no address yet, and whoever answers at the usual one is another Eva.
            running: if known { home::version_running(address) } else { None },
        }
    }

    /// The program that starts Eva here: the one that does it already, else the app's own.
    pub fn daemon(&self, own: &Path) -> PathBuf {
        self.service.clone().or_else(|| self.terminal.clone()).unwrap_or_else(|| own.join("eva-d"))
    }

    pub fn fit(&self, host: &dyn SetupHost, own: &Path) -> Fit {
        let daemon = self.daemon(own);
        let ours = daemon.starts_with(own);
        let version = self.running.clone().or_else(|| version_of(host, &daemon));
        let Some(version) = version else { return Fit::Same };
        match compare(&version, VERSION) {
            Ordering::Equal => Fit::Same,
            Ordering::Less => Fit::Older(version, daemon.parent().filter(|_| !ours).map(Path::to_path_buf)),
            Ordering::Greater => Fit::Newer(version),
        }
    }
}

fn version_of(host: &dyn SetupHost, daemon: &Path) -> Option<String> {
    let said = host.run_command(&daemon.to_string_lossy(), &["--version"]).ok().filter(|said| said.success)?;
    said.stdout.trim().strip_prefix("eva-d ").map(str::to_owned)
}

/// By number, so that 0.9.0 comes before 0.24.1.
fn compare(a: &str, b: &str) -> Ordering {
    let parts = |text: &str| text.split(['-', '+']).next().unwrap_or_default().split('.').map(|part| part.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a).cmp(&parts(b))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A stranger's Mac in a temporary folder. Files are real there, programs are not started.
    pub(crate) struct Mac {
        home: tempfile::TempDir,
        pub said: String,
        pub ran: RefCell<Vec<String>>,
    }

    impl Mac {
        pub(crate) fn new() -> Self {
            Self { home: tempfile::tempdir().unwrap(), said: String::new(), ran: RefCell::default() }
        }
    }

    impl SetupHost for Mac {
        fn platform(&self) -> Platform { Platform::MacOs }
        fn home_dir(&self) -> PathBuf { self.home.path().canonicalize().unwrap() }
        fn exists(&self, path: &Path) -> bool { path.exists() }
        fn is_dir(&self, path: &Path) -> bool { path.is_dir() }
        fn read_to_string(&self, path: &Path) -> io::Result<String> { std::fs::read_to_string(path) }
        fn create_dir_all(&self, path: &Path, owner: bool) -> io::Result<()> { RealHost.create_dir_all(path, owner) }
        fn write_file(&self, path: &Path, content: &str, owner: bool) -> io::Result<()> { RealHost.write_file(path, content, owner) }
        fn remove_file(&self, path: &Path) -> io::Result<()> { std::fs::remove_file(path) }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> { std::fs::remove_dir_all(path) }
        fn path_mode(&self, path: &Path) -> io::Result<Option<u32>> { RealHost.path_mode(path) }
        fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> { RealHost.set_mode(path, mode) }
        fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            self.ran.borrow_mut().push(format!("{program} {}", args.join(" ")));
            Ok(CommandOutput { stdout: self.said.clone(), ..CommandOutput::ok() })
        }
        fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> { buf.fill(7); Ok(()) }
        fn is_port_free(&self, _: &str, _: u16) -> bool { true }
        fn scan_endpoints(&self) -> eva_endpoints::ScanResult { eva_endpoints::ScanResult { endpoints: vec![], hints: vec![] } }
        fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError> { Ok(vec![]) }
    }

    /// Nothing listens there.
    fn nobody() -> Address {
        Address::of_bind("127.0.0.1:9").unwrap()
    }

    #[test]
    fn a_new_mac_uses_the_programs_of_the_app() {
        let (mac, own) = (Mac::new(), Path::new("/Applications/Eva.app/Contents/MacOS"));
        let found = Found::look(&mac, &mac.home_dir().join("data"), &nobody(), own);
        assert_eq!(found, Found::default());
        assert_eq!(found.daemon(own), own.join("eva-d"));
    }

    #[test]
    fn the_eva_that_is_there_stays_the_only_one() {
        let (mut mac, own) = (Mac::new(), Path::new("/Applications/Eva.app/Contents/MacOS"));
        let data = mac.home_dir().join("data");
        let theirs = mac.home_dir().join(".local/bin/eva-d");
        mac.write_file(&data.join("eva.toml"), "", true).unwrap();
        mac.write_file(&theirs, "", false).unwrap();
        mac.write_file(&eva_setup::launchd_plist_path(&mac.home_dir()), &eva_setup::render_launchd_plist(&theirs, &data), false).unwrap();
        let found = Found::look(&mac, &data, &nobody(), own);
        assert!(found.data);
        assert_eq!(found.daemon(own), theirs);
        for (said, fit) in [
            (VERSION.to_owned(), Fit::Same),
            ("0.9.0".into(), Fit::Older("0.9.0".into(), theirs.parent().map(Path::to_path_buf))),
            ("99.0.0".into(), Fit::Newer("99.0.0".into())),
        ] {
            mac.said = format!("eva-d {said}\n");
            assert_eq!(found.fit(&mac, own), fit);
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_into_the_app_are_no_other_programs() {
        let mac = Mac::new();
        let own = mac.home_dir().join("Eva.app/Contents/MacOS");
        mac.write_file(&own.join("eva-d"), "", false).unwrap();
        std::fs::create_dir_all(mac.home_dir().join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(own.join("eva-d"), mac.home_dir().join(".local/bin/eva-d")).unwrap();
        let found = Found::look(&mac, &mac.home_dir().join("data"), &nobody(), &own);
        assert_eq!(found.terminal, None);
        // An app that was replaced while Eva ran: only a restart is missing.
        let old = Found { running: Some("0.1.0".into()), ..found };
        assert_eq!(old.fit(&mac, &own), Fit::Older("0.1.0".into(), None));
    }

    #[test]
    fn a_test_copy_stays_inside_its_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let copy = super::Mac::for_app("dev.eva.apptest", dir.path());
        assert!(copy.home_dir().starts_with(dir.path()));
        assert!(copy.run_command("launchctl", &["load", "-w", "/nowhere"]).unwrap().stdout.is_empty());
        assert!(!super::Mac::for_app(APP_ID, dir.path()).is_test());
    }
}

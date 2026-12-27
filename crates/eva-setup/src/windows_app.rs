//! What Windows keeps about Eva for one person: her name and icon on notifications, the `eva:`
//! links in them, and that she starts when the person signs in. The installer writes the same
//! entries, and `eva-tray` writes them when they are missing.

use std::io;
use std::path::{Path, PathBuf};

/// Under this name Windows shows Eva's notifications and keeps the switch for them.
pub const APP_ID: &str = "Eva.Workspace";
pub const APP_KEY: &str = r"Software\Classes\AppUserModelId\Eva.Workspace";
/// The programs that start when the person signs in, and Eva's name among them.
pub const START_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const START_NAME: &str = "Eva";
/// Where Windows keeps what the person chose under "Startup apps".
pub const START_SWITCH: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const LINK_KEY: &str = r"Software\Classes\eva";
const LINK_COMMAND_KEY: &str = r"Software\Classes\eva\shell\open\command";

/// What runs when the person signs in. `home` only for an Eva with a data folder of its own.
pub fn start_command(tray: &Path, home: Option<&Path>) -> String {
    format!("{} --no-open", command(tray, home))
}

fn command(tray: &Path, home: Option<&Path>) -> String {
    let home = home.map(|home| format!(" --home \"{}\"", home.display().to_string().trim_end_matches('\\')));
    format!("\"{}\"{}", tray.display(), home.unwrap_or_default())
}

/// Key, name and value of every entry, all below the person's own part of the registry.
pub fn app_entries(tray: &Path, home: Option<&Path>, icon: &Path) -> [(&'static str, &'static str, String); 5] {
    [
        (APP_KEY, "DisplayName", "Eva".into()),
        (APP_KEY, "IconUri", icon.display().to_string()),
        (LINK_KEY, "", "URL:Eva".into()),
        (LINK_KEY, "URL Protocol", String::new()),
        // `--page` comes last and takes one word, so an address cannot add an option.
        (LINK_COMMAND_KEY, "", format!("{} --page \"%1\"", command(tray, home))),
    ]
}

/// The program in an entry such as `"C:\...\eva-tray.exe" --page "%1"`.
pub fn program_of(command: &str) -> Option<PathBuf> {
    Some(PathBuf::from(command.strip_prefix('"')?.split_once('"')?.0))
}

/// Windows writes this value only when somebody used the switch. Its first byte is even while the
/// app may start.
pub fn switched_off(switch: &[u8]) -> bool {
    switch.first().is_some_and(|byte| byte % 2 == 1)
}

/// The data folder that a start entry belongs to, `usual` when it names none. `None` when the entry
/// starts something else than Eva.
pub fn started_home(entry: &str, usual: &Path) -> Option<PathBuf> {
    let program = program_of(entry)?.to_string_lossy().to_ascii_lowercase();
    let home = entry.split_once(" --home \"").and_then(|(_, rest)| rest.split_once('"')).map(|(home, _)| home.into());
    program.ends_with("\\eva-tray.exe").then(|| home.unwrap_or_else(|| usual.into()))
}

/// Whether Windows starts the Eva with this data folder when the person signs in. The setup file and
/// `eva-tray` write that entry. It is another one than the scheduled task of `eva setup`.
pub fn starts_at_sign_in(data_dir: &Path, home: &Path) -> bool {
    let Some(entry) = registry::text(START_KEY, START_NAME) else { return false };
    started_home(&entry, &home.join(".eva-runtime")).is_some_and(|started| crate::paths_match(&started, data_dir))
        && program_of(&entry).is_some_and(|program| program.is_file())
        && !registry::bytes(START_SWITCH, START_NAME).is_some_and(|switch| switched_off(&switch))
}

/// Tell Windows about Eva, unless an Eva that is still there has done so.
pub fn register_app(tray: &Path, home: Option<&Path>, icon: &Path) -> io::Result<()> {
    let link = registry::text(LINK_COMMAND_KEY, "").and_then(|command| program_of(&command));
    if registry::text(APP_KEY, "DisplayName").is_some() && link.is_some_and(|program| program.is_file()) {
        return Ok(());
    }
    app_entries(tray, home, icon).iter().try_for_each(|(key, name, value)| registry::set_text(key, name, value))
}

/// The person's own part of the Windows registry. Empty on every other system.
pub mod registry {
    use std::io;

    #[cfg(windows)]
    use winreg::{enums::HKEY_CURRENT_USER, RegKey};

    #[cfg(windows)]
    fn open(key: &str) -> Option<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey(key).ok()
    }

    #[cfg(windows)]
    pub fn text(key: &str, name: &str) -> Option<String> {
        open(key)?.get_value(name).ok()
    }

    #[cfg(windows)]
    pub fn number(key: &str, name: &str) -> Option<u32> {
        open(key)?.get_value(name).ok()
    }

    #[cfg(windows)]
    pub fn bytes(key: &str, name: &str) -> Option<Vec<u8>> {
        Some(open(key)?.get_raw_value(name).ok()?.bytes)
    }

    #[cfg(windows)]
    pub fn set_text(key: &str, name: &str, value: &str) -> io::Result<()> {
        RegKey::predef(HKEY_CURRENT_USER).create_subkey(key)?.0.set_value(name, &value)
    }

    #[cfg(not(windows))]
    pub fn text(_key: &str, _name: &str) -> Option<String> {
        None
    }

    #[cfg(not(windows))]
    pub fn number(_key: &str, _name: &str) -> Option<u32> {
        None
    }

    #[cfg(not(windows))]
    pub fn bytes(_key: &str, _name: &str) -> Option<Vec<u8>> {
        None
    }

    #[cfg(not(windows))]
    pub fn set_text(_key: &str, _name: &str, _value: &str) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entries_start_eva_with_the_page_as_the_last_word() {
        let tray = Path::new(r"C:\Users\Demo User\AppData\Local\Programs\Eva\eva-tray.exe");
        assert_eq!(start_command(tray, None), format!("\"{}\" --no-open", tray.display()));
        assert_eq!(
            start_command(Path::new("eva-tray.exe"), Some(Path::new(r"D:\Eva data\"))),
            "\"eva-tray.exe\" --home \"D:\\Eva data\" --no-open"
        );

        let entries = app_entries(tray, None, Path::new(r"C:\Eva\eva.png"));
        assert!(entries.iter().all(|(key, _, _)| key.starts_with(r"Software\Classes\")));
        let link = &entries.last().unwrap().2;
        assert_eq!(link, &format!("\"{}\" --page \"%1\"", tray.display()));
        assert_eq!(program_of(link).as_deref(), Some(tray));
        assert_eq!(program_of("eva-tray.exe"), None);
        assert!(APP_KEY.ends_with(APP_ID));
    }

    #[test]
    fn a_start_entry_belongs_to_one_data_folder() {
        let (tray, usual) = (Path::new(r"C:\Users\Demo User\Eva\Eva-Tray.exe"), Path::new(r"C:\Users\Demo User\.eva-runtime"));
        assert_eq!(started_home(&start_command(tray, None), usual).as_deref(), Some(usual));
        let own = Path::new(r"D:\Eva data");
        assert_eq!(started_home(&start_command(tray, Some(own)), usual).as_deref(), Some(own));
        for other in [r#""C:\Other\tool.exe" --no-open"#, r#""C:\Other\not-eva-tray.exe" --no-open"#, "eva-tray.exe", ""] {
            assert_eq!(started_home(other, usual), None, "{other}");
        }
        // What Windows 11 writes for an app that may start and one that may not.
        assert!(!switched_off(&[2, 0, 0, 0]) && switched_off(&[3, 0, 0, 0]) && !switched_off(&[]));
    }
}

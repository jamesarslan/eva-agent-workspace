use super::*;
use eva_setup::{CommandOutput, Platform};
use std::{fs, io};

/// The folders of a stranger's Mac. It starts no program.
struct Mac(tempfile::TempDir);

impl SetupHost for Mac {
    fn platform(&self) -> Platform { Platform::MacOs }
    fn home_dir(&self) -> PathBuf { self.0.path().into() }
    fn exists(&self, path: &Path) -> bool { path.exists() }
    fn is_dir(&self, path: &Path) -> bool { path.is_dir() }
    fn read_to_string(&self, path: &Path) -> io::Result<String> { fs::read_to_string(path) }
    fn create_dir_all(&self, path: &Path, _: bool) -> io::Result<()> { fs::create_dir_all(path) }
    fn write_file(&self, path: &Path, content: &str, _: bool) -> io::Result<()> {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, content)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> { fs::remove_file(path) }
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> { fs::remove_dir_all(path) }
    fn path_mode(&self, _: &Path) -> io::Result<Option<u32>> { Ok(None) }
    fn set_mode(&self, _: &Path, _: u32) -> io::Result<()> { Ok(()) }
    fn run_command(&self, program: &str, _: &[&str]) -> io::Result<CommandOutput> { panic!("{program} must not start") }
    fn random_bytes(&self, _: &mut [u8]) -> Result<(), String> { Ok(()) }
    fn is_port_free(&self, _: &str, _: u16) -> bool { true }
    fn scan_endpoints(&self) -> eva_endpoints::ScanResult { eva_endpoints::ScanResult { endpoints: vec![], hints: vec![] } }
    fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError> { Ok(vec![]) }
}

fn mac() -> Mac {
    Mac(tempfile::tempdir().unwrap())
}

#[test]
fn notifications_say_what_the_app_said_and_nothing_else_is_guessed() {
    let row = |said: &str| notifications(Some(Ok(said.into())));
    assert_eq!((row("on").state, row("on").button), (State::On, None));
    assert_eq!((row("off").state, row("off").button), (State::Off, Some(SETTINGS)));
    assert_eq!((row("not_asked").state, row("not_asked").button), (State::NotAsked, Some("Allow")));
    assert_eq!(row("a newer word").state, State::Unknown);
    assert_eq!(notifications(Some(Err("silent".into()))).state, State::Unknown);
    let none = notifications(None);
    assert_eq!((none.state, none.button), (State::Unknown, None));
    assert!(none.why.contains("Script Editor"));
}

#[test]
fn speaking_has_no_button_before_macos_has_asked() {
    for row in [microphone, speech] {
        assert_eq!((row("on").state, row("on").button, row("on").needed), (State::On, None, false));
        assert_eq!((row("off").state, row("off").button), (State::Off, Some(SETTINGS)));
        assert_eq!((row("not_asked").state, row("not_asked").button), (State::NotAsked, None));
        assert!(row("not_asked").why.starts_with("macOS asks when"));
        assert_eq!(row("a newer word").state, State::Unknown);
    }
    let (first, speaking) = by_app(Some(Ok(r#"{"notifications":"on","microphone":"not_asked","speech":"off"}"#.into())));
    assert_eq!((first.id, first.state), (NOTIFICATIONS, State::On));
    assert_eq!(speaking.iter().map(|row| (row.id, row.state)).collect::<Vec<_>>(), [(MICROPHONE, State::NotAsked), (SPEECH, State::Off)]);
    // With the speech engine of macOS 26 nobody has to allow speech recognition.
    let (_, speaking) = by_app(Some(Ok(r#"{"notifications":"on","microphone":"on"}"#.into())));
    assert_eq!(speaking.iter().map(|row| row.id).collect::<Vec<_>>(), [MICROPHONE]);
    // An app from before, and one that does not answer.
    for said in [Some(Ok("off".into())), Some(Err("silent".into())), None] {
        assert_eq!(by_app(said.clone()), (notifications(said), vec![]));
    }
}

#[test]
fn starting_at_sign_in_writes_one_entry_and_starts_nothing() {
    let (mac, daemon) = (mac(), Path::new("/Applications/Eva.app/Contents/MacOS/eva-d"));
    let data = mac.home_dir().join("data");
    assert_eq!(start(&mac, &data, "").button, Some("Turn on"));
    start_at_sign_in(&mac, &data, daemon).unwrap();
    assert_eq!(start(&mac, &data, "").state, State::On);
    let off = start(&mac, &data, "\tdisabled services = {\n\t\t\"dev.eva.daemon\" => disabled\n\t}");
    assert_eq!((off.state, off.button), (State::Off, Some(SETTINGS)));
    assert_eq!(start(&mac, &data, "\t\t\"dev.eva.daemon\" => enabled").state, State::On);

    // Another data folder gets its own entry, and the first one stays.
    let second = mac.home_dir().join("second");
    start_at_sign_in(&mac, &second, daemon).unwrap();
    assert_eq!(start(&mac, &data, "").state, State::On);
    assert_eq!(start(&mac, &second, "").state, State::On);
}

#[test]
fn a_program_on_a_disk_image_is_never_registered() {
    let mac = mac();
    for place in ["/Volumes/Eva/Eva.app/Contents/MacOS/eva-d", "/private/var/folders/xy/T/AppTranslocation/1-2/d/Eva.app/Contents/MacOS/eva-d"] {
        let said = start_at_sign_in(&mac, &mac.home_dir().join("data"), Path::new(place)).unwrap_err();
        assert!(said.contains("Applications"), "{said}");
    }
    assert!(!mac.home_dir().join("Library").exists());
}

#[test]
fn an_unknown_name_opens_nothing() {
    assert!(ask("screen_recording").unwrap_err().contains("no permission called"));
}

use super::*;

fn bundle(folder: &Path, name: &str, calls_itself: &str) -> PathBuf {
    let app = folder.join(format!("{name}.app"));
    fs::create_dir_all(app.join("Contents")).unwrap();
    let info = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleName</key><string>{calls_itself}</string></dict></plist>");
    fs::write(app.join("Contents/Info.plist"), info).unwrap();
    app
}

fn names(apps: &[App]) -> Vec<&str> {
    apps.iter().map(|app| app.name.as_str()).collect()
}

#[test]
#[cfg_attr(windows, ignore = "bundles are something of a Mac")]
fn desktop_list_has_the_names_in_the_folders_and_the_open_apps_first() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path();
    let notes = bundle(folder, "Notes", "Notes");
    bundle(folder, "7 Days & Nights 2.0", "Days");
    bundle(&folder.join("Utilities"), "Terminal", "Terminal");
    bundle(&folder.join("One/Two/Three"), "Too deep", "Too deep");
    bundle(&notes.join("Contents/Helpers"), "Inner helper", "Inner helper");
    bundle(folder, "Turned\u{202e}round", "Turned");
    fs::write(folder.join("readme.app"), "a file").unwrap();
    let finder = bundle(&folder.join("System.elsewhere"), "Finder", "Finder");

    let apps = installed(&[folder.to_path_buf()]);
    let open = vec![("Notes".into(), notes.clone()), ("Finder".into(), finder), ("Inner helper".into(), notes.join("Contents/Helpers/Inner helper.app"))];
    let apps = together(apps, open);
    assert_eq!(names(&apps), ["Finder", "Notes", "7 Days & Nights 2.0", "Terminal"]);
    assert_eq!(apps.iter().filter(|app| app.running).count(), 2);

    // A folder that is not there and an answer Eva cannot read only make the list shorter.
    assert!(together(installed(&[folder.join("missing")]), open_apps("lsappinfo: error")).is_empty());
}

#[test]
fn desktop_reads_only_apps_with_windows_from_the_system_list() {
    let answer = r#" 0) "loginwindow" ASN:0x0-0x1001:
    bundleID="com.example.login"
    bundle path="/System/Library/CoreServices/loginwindow.app"
    pid = 1 type="UIElement" flavor=3
 1) "Code" ASN:0x0-0x2002:
    bundleID="com.example.editor"
    bundle path="/Applications/Visual Studio Code.app"
    executable path="/Applications/Visual Studio Code.app/Contents/MacOS/Electron"
    pid = 2 type="Foreground" flavor=3
"#;
    assert_eq!(open_apps(answer), [("Code".into(), PathBuf::from("/Applications/Visual Studio Code.app"))]);
}

#[test]
fn desktop_takes_any_name_from_its_own_list_and_stays_strict_with_others() {
    let temp = tempfile::tempdir().unwrap();
    let path = bundle(temp.path(), "7 Days & Nights 2.0", "Days");
    let apps = [App { name: "7 Days & Nights 2.0".into(), running: false, path: path.clone(), shown: None }];
    let target = choose("7 days & nights 2.0", false, Some(&apps)).unwrap();
    assert_eq!((target.name.as_str(), target.selector.as_str()), ("7 Days & Nights 2.0", path.to_str().unwrap()));

    assert_eq!(choose("Test", true, Some(&apps)), Err(Cause::NoApp("Test".into())));
    for strange in ["", "../7 Days", "/Applications/Notes.app", "Notes'); inspect('"] {
        assert_eq!(choose(strange, false, Some(&apps)), Err(BAD.into()), "{strange:?}");
        assert_eq!(choose(strange, false, None), Err(BAD.into()), "{strange:?}");
    }
    // Without a list the name goes to the package as it was typed.
    assert_eq!(choose("Notes", true, None).unwrap().selector, "Notes");
}

#[cfg(target_os = "macos")]
#[test]
fn desktop_finds_an_app_by_the_name_it_gives_itself() {
    let temp = tempfile::tempdir().unwrap();
    let path = bundle(temp.path(), "Visual Studio Code", "Code");
    let apps = [App { name: "Visual Studio Code".into(), running: false, path, shown: None }];
    let target = choose("code", true, Some(&apps)).unwrap();
    assert_eq!(target.name, "Visual Studio Code");
    assert_eq!(target.names, ["Code", "Visual Studio Code"]);
    assert_eq!(choose("Cod", true, Some(&apps)), Err(Cause::NoApp("Cod".into())));
}

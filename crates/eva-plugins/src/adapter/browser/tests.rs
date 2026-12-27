use super::*;
use crate::{FakeProgramLookup, Harness, MemoryVault, RowStatus};
use eva_mcp::TransportConfig;
use std::fs;

/// On a Mac every account has Eva's own browser from the start and keeps it.
const MAC: bool = cfg!(target_os = "macos");

/// A stand-in for the small browser in this data folder.
pub(in crate::adapter) fn small_browser(home: &Path) {
    install::publish(&package().unwrap(), home, &Fake(true), false, &Default::default(), || Ok(())).unwrap();
}

/// A stand-in for the browser of the sign-in window.
pub(in crate::adapter) fn chrome(home: &Path) {
    install::publish(&chrome_package().unwrap(), home, &Fake(true), false, &Default::default(), || Ok(())).unwrap();
}

struct Fake(bool);
impl install::Installer for Fake {
    fn install(&self, package: &Package, dir: &Path, _: &crate::Progress) -> Result<(), Error> {
        if !self.0 {
            return Err(Error::validation("unexpected installation"));
        }
        let exe = dir.join(package.cli);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "test fixture").unwrap();
        if let Some(Release { build, .. }) = release_of(package.pin) {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let folder = dir.join(build.parts().0);
            fs::write(folder.join("icudtl.dat"), "test resource").unwrap();
            for (link, to) in build.links {
                let link = folder.join(link);
                fs::create_dir_all(link.parent().unwrap()).unwrap();
                #[cfg(unix)]
                std::os::unix::fs::symlink(to, link).unwrap();
                #[cfg(not(unix))]
                panic!("no link to {to} here: {link:?}");
            }
            let checksum = files::fingerprint(dir, build, true).unwrap();
            assert!(!files::verify(dir, build, "bad checksum"));
            assert!(!files::intact(dir, build, "bad checksum"));
            assert!(files::verify(dir, build, &checksum));
        }
        Ok(())
    }
}

#[test]
fn the_log_the_small_browser_writes_on_windows_is_no_damage_and_any_other_file_is() {
    let Some(package) = package() else {
        return;
    };
    let home = tempfile::tempdir().unwrap();
    small_browser(home.path());
    let folder = package.installed(home.path()).unwrap().parent().unwrap().to_owned();
    fs::write(folder.join("debug.log"), "a warning").unwrap();
    assert_eq!(package.installed(home.path()).is_some(), cfg!(windows));
    fs::remove_file(folder.join("debug.log")).unwrap();
    assert!(package.installed(home.path()).is_some());
    fs::write(folder.join("other.log"), "a warning").unwrap();
    assert!(package.installed(home.path()).is_none());
}

/// A backup or an image of a container can keep whole seconds only.
#[test]
fn a_copy_with_other_times_is_whole_and_a_changed_file_is_not() {
    let home = tempfile::tempdir().unwrap();
    let (dir, build) = (home.path(), &SHELL);
    let folder = dir.join(build.parts().0);
    fs::create_dir_all(&folder).unwrap();
    let program = dir.join(build.cli);
    fs::write(&program, "test fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let data = folder.join("icudtl.dat");
    fs::write(&data, "test resource").unwrap();
    let sum = files::fingerprint(dir, build, true).unwrap();
    assert!(files::verify(dir, build, &sum));
    let look = || fs::read_to_string(dir.join(".browser-files")).unwrap();
    let touched = |seconds| {
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
        fs::File::options().write(true).open(&data).unwrap().set_modified(time).unwrap();
    };
    let before = look();
    touched(1_700_000_000);
    assert!(files::intact(dir, build, &sum));
    // The next Eva does not read all of it again.
    assert_ne!(look(), before);
    assert!(files::intact(dir, build, "not looked at"));

    // The same size and another content is damage, and a copy without the old look is compared too.
    fs::write(&data, "TEST resource").unwrap();
    touched(1_700_000_001);
    assert!(!files::intact(dir, build, &sum));
    fs::write(&data, "test resource").unwrap();
    touched(1_700_000_002);
    fs::remove_file(dir.join(".browser-files")).unwrap();
    assert!(files::intact(dir, build, &sum));
}

#[test]
fn private_browser_requires_explicit_selection_per_account_and_never_grants_tools() {
    use BrowserAction::*;
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let names = ["playwright", "chrome-devtools", "playwright"];
    let ids = [0, 1, 2].map(|index| {
        let account = store
            .save_unassigned_account(
                names[index],
                ["Primary", "Inspector", "Other"][index],
                &Default::default(),
                &Default::default(),
            )
            .unwrap();
        assert_eq!(account.managed_browser, MAC);
        account.id
    });
    let set = |index: usize, expected, action, install| {
        store.change_browser(&ids[index], names[index], expected, action, &Fake(install))
    };
    assert!(set(0, MAC, Install, true).is_err());
    assert!(store
        .change_browser(&ids[0], names[1], MAC, Install, &Fake(true))
        .is_err());
    assert!(!home.path().join("plugin-adapters").exists());
    for service in &names[..2] {
        store
            .prepare_adapter(service, None, false, &Fake(true))
            .unwrap();
    }
    assert!(set(0, MAC, Use, true).is_err());
    let Some(package) = package() else {
        assert!(set(0, MAC, Install, true).is_err());
        assert!(!store.account(&ids[0]).unwrap().managed_browser);
        return;
    };
    assert!(set(0, !MAC, Install, true).is_err());
    assert!(set(0, MAC, Install, true).unwrap());
    assert_eq!(store.account(&ids[1]).unwrap().managed_browser, MAC);
    assert_eq!(store.account(&ids[2]).unwrap().managed_browser, MAC);
    assert!(set(1, MAC, Use, false).unwrap());
    let binary = package.installed(home.path()).unwrap();
    let programs = FakeProgramLookup::new(&["node"]);
    for (i, id) in ids.iter().enumerate() {
        let account = store.account(id).unwrap();
        let own = MAC || i < 2;
        assert_eq!(account.managed_browser, own);
        assert!(
            account.allowed_tools.is_empty()
                && account.enabled.omp_chat_tools.is_empty()
                && account.enabled.pi_chat_tools.is_empty()
        );
        assert_eq!(account.enabled.eva, Some(false));
        let cfg = store.mcp_config(id, &programs).unwrap();
        let TransportConfig::Stdio {
            command,
            args,
            secret_env,
            ..
        } = cfg.transport
        else {
            unreachable!()
        };
        assert!(secret_env.is_empty());
        assert_eq!(command, "node");
        assert!(args.contains(&"--isolated".to_owned()));
        assert_eq!(args.contains(&binary.to_string_lossy().into_owned()), own);
        if own {
            assert_eq!(
                args.iter().filter(|a| a.as_str() == "--headless").count(),
                1
            );
            assert_eq!(
                args[args.len() - 2],
                if i != 1 {
                    "--executable-path"
                } else {
                    "--executablePath"
                }
            );
        }
    }
    let entry = store.catalog().get("playwright").unwrap();
    let mut args = ["-y", "package", "--isolated", "--user-data-dir", "other"]
        .map(String::from)
        .to_vec();
    assert!(configure(&store.adapter_state(entry), &mut args, home.path()).is_err());
    assert_eq!(set(0, true, System, false).is_ok(), !MAC);
    assert!(store.account(&ids[1]).unwrap().managed_browser);
    assert_eq!(store.account(&ids[0]).unwrap().managed_browser, MAC);
}

#[cfg(target_os = "macos")]
#[test]
fn on_a_mac_a_plugin_never_starts_the_browser_of_the_person() {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let programs = FakeProgramLookup::new(&["node", "npx"]);
    for (service, flag) in [("playwright", "--executable-path"), ("chrome-devtools", "--executablePath")] {
        let id = store.save_unassigned_account(service, service, &Default::default(), &Default::default()).unwrap().id;
        // Saved by an Eva that still used the installed Chrome.
        let old = fs::read_to_string(store.store_path()).unwrap().replace("\"managed_browser\": true", "\"managed_browser\": false");
        assert!(!old.contains("\"managed_browser\": true"));
        fs::write(store.store_path(), old).unwrap();
        assert!(store.account(&id).unwrap().managed_browser);
        // Without the small browser it says what is missing and starts nothing.
        let missing = store.mcp_config(&id, &programs).unwrap_err().to_string();
        assert_eq!(missing, crate::headless::NEEDED);
        let ready = store.test_account_ready(&id, &programs).unwrap();
        assert!(!ready.ready && ready.summary.contains("small browser"), "{ready:?}");
        let small = package().unwrap();
        small_browser(home.path());
        // The adapter does not have to be installed for that.
        let TransportConfig::Stdio { command, args, .. } = store.mcp_config(&id, &programs).unwrap().transport else { unreachable!() };
        let program = small.installed(home.path()).unwrap().to_string_lossy().into_owned();
        assert!(args.contains(&"--isolated".to_owned()));
        assert_eq!((command.as_str(), &args[args.len() - 3..]), ("npx", &["--headless".to_owned(), flag.into(), program][..]));
        fs::remove_dir_all(small.folder(home.path())).unwrap();
        let entry = store.catalog().get(service).unwrap();
        assert_eq!(store.browser_setup(entry).unwrap().system, None);
    }
}

#[test]
fn omp_gets_the_small_browser_on_a_mac_once_it_is_there() {
    let home = tempfile::tempdir().unwrap();
    let given = || {
        let mut omp = std::process::Command::new("omp");
        crate::headless::for_omp(home.path(), &mut omp);
        let found = omp.get_envs().find_map(|(_, value)| value.map(std::path::PathBuf::from));
        found
    };
    assert_eq!(given(), None);
    let Some(small) = package() else { return };
    small_browser(home.path());
    let chosen = std::env::var_os("PUPPETEER_EXECUTABLE_PATH").is_some();
    let ours = small.installed(home.path()).filter(|_| MAC && !chosen);
    assert_eq!(given(), ours);
    // In a session of Work an OMP that already has its own browser keeps it.
    let person = tempfile::tempdir().unwrap();
    let work = || {
        let mut omp = std::process::Command::new("omp");
        crate::headless::for_omp_work(home.path(), Some(person.path()), &mut omp);
        let found = omp.get_envs().find_map(|(_, value)| value.map(std::path::PathBuf::from));
        found
    };
    let own = person.path().join(".omp/puppeteer/chrome");
    fs::create_dir_all(&own).unwrap();
    assert_eq!(work(), ours);
    fs::create_dir(own.join("mac_arm-1")).unwrap();
    assert_eq!(work(), None);
}

#[test]
fn missing_managed_browser_blocks_every_launch_until_repaired_or_deselected() {
    use BrowserAction::*;
    let Some(package) = package() else { return };
    let home = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let service = "playwright";
    let entry = store.catalog().get(service).unwrap();
    let id = store
        .save_unassigned_account(service, "Trial", &Default::default(), &Default::default())
        .unwrap()
        .id;
    store
        .set_enabled(&id, Some(Harness::Omp), Some(root.path()), true, false)
        .unwrap();
    store.allow_tool(&id, "browser_snapshot").unwrap();
    store
        .set_omp_chat_tools(&id, &["browser_snapshot".into()])
        .unwrap();
    let before = store.account(&id).unwrap();
    store
        .prepare_adapter(service, None, false, &Fake(true))
        .unwrap();
    store
        .change_browser(&id, service, MAC, Install, &Fake(true))
        .unwrap();
    let programs = FakeProgramLookup::new(&["node", "npm", "npx"]);
    let rows = || {
        store
            .rows(root.path(), Harness::Omp, &Default::default())
            .unwrap()
    };
    let binary = package.installed(home.path()).unwrap();
    assert!(rows()[0]
        .server
        .args
        .contains(&binary.to_string_lossy().into_owned()));
    let previous = fs::read(store.store_path()).unwrap();
    fs::remove_file(binary.with_file_name("icudtl.dat")).unwrap();
    let info = store.browser_setup(entry).unwrap();
    assert!(!info.installed && info.damaged);
    assert!(!store.account(&id).unwrap().ready);
    assert!(!store.test_account_ready(&id, &programs).unwrap().ready);
    assert!(store.mcp_config(&id, &programs).is_err());
    assert_eq!(rows()[0].status, RowStatus::Skipped);
    assert!(store
        .change_browser(&id, service, true, Install, &Fake(true))
        .is_err());
    assert!(store
        .change_browser(&id, service, true, Repair, &Fake(false))
        .is_err());
    assert_eq!(fs::read(store.store_path()).unwrap(), previous);
    assert!(store
        .change_browser(&id, service, true, Repair, &Fake(true))
        .unwrap());
    let restored = package.installed(home.path()).unwrap();
    assert_ne!(restored, binary);
    assert!(store.mcp_config(&id, &programs).is_ok());
    if MAC {
        return;
    }
    fs::remove_file(restored).unwrap();
    assert!(!store
        .change_browser(&id, service, true, System, &Fake(false))
        .unwrap());
    let after = store.account(&id).unwrap();
    assert_eq!(after.enabled, before.enabled);
    assert_eq!(after.allowed_tools, before.allowed_tools);
    assert!(!after.managed_browser && after.ready);
}

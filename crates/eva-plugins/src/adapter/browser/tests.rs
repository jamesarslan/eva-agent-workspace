use super::*;
use crate::{FakeProgramLookup, Harness, MemoryVault, RowStatus};
use eva_mcp::TransportConfig;
use std::fs;

struct Fake(bool);
impl install::Installer for Fake {
    fn install(&self, package: &Package, dir: &Path) -> Result<(), Error> {
        if !self.0 {
            return Err(Error::validation("unexpected installation"));
        }
        let exe = dir.join(package.cli);
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "test fixture").unwrap();
        if package.pin == PIN {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
            }
            fs::write(dir.join("shell/icudtl.dat"), "test resource").unwrap();
            let checksum = files::fingerprint(dir, true).unwrap();
            assert!(!files::verify(dir, "bad checksum"));
            assert!(!files::intact(dir));
            assert!(files::verify(dir, &checksum));
        }
        Ok(())
    }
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
        assert!(!account.managed_browser);
        account.id
    });
    let set = |index: usize, expected, action, install| {
        store.change_browser(&ids[index], names[index], expected, action, &Fake(install))
    };
    assert!(set(0, false, Install, true).is_err());
    assert!(store
        .change_browser(&ids[0], names[1], false, Install, &Fake(true))
        .is_err());
    assert!(!home.path().join("plugin-adapters").exists());
    for service in &names[..2] {
        store
            .prepare_adapter(service, None, false, &Fake(true))
            .unwrap();
    }
    assert!(set(0, false, Use, true).is_err());
    let Some(package) = package() else {
        assert!(set(0, false, Install, true).is_err());
        assert!(!store.account(&ids[0]).unwrap().managed_browser);
        return;
    };
    assert!(set(0, true, Install, true).is_err());
    assert!(set(0, false, Install, true).unwrap());
    assert!(!store.account(&ids[1]).unwrap().managed_browser);
    assert!(!store.account(&ids[2]).unwrap().managed_browser);
    assert!(set(1, false, Use, false).unwrap());
    let binary = package.installed(home.path()).unwrap();
    let programs = FakeProgramLookup::new(&["node"]);
    for (i, id) in ids.iter().enumerate() {
        let account = store.account(id).unwrap();
        assert_eq!(account.managed_browser, i < 2);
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
        assert_eq!(args.contains(&binary.to_string_lossy().into_owned()), i < 2);
        if i < 2 {
            assert_eq!(
                args.iter().filter(|a| a.as_str() == "--headless").count(),
                1
            );
            assert_eq!(
                args[args.len() - 2],
                if i == 0 {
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
    assert!(set(0, true, System, false).unwrap());
    assert!(store.account(&ids[1]).unwrap().managed_browser);
    assert!(!store.account(&ids[0]).unwrap().managed_browser);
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
        .change_browser(&id, service, false, Install, &Fake(true))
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
    let info = store.browser_setup(entry, &programs).unwrap();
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
    fs::remove_file(restored).unwrap();
    assert!(!store
        .change_browser(&id, service, true, System, &Fake(false))
        .unwrap());
    let after = store.account(&id).unwrap();
    assert_eq!(after.enabled, before.enabled);
    assert_eq!(after.allowed_tools, before.allowed_tools);
    assert!(!after.managed_browser && after.ready);
}

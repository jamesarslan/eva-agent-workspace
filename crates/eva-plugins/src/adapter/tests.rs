use super::*;
use crate::{FakeProgramLookup, Harness, MemoryVault};
use eva_mcp::TransportConfig;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn adapter_install_lock_allows_immediate_retry_with_an_inherited_descriptor() {
    let home = tempfile::tempdir().unwrap();
    let open = || {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(home.path().join("install.lock"))
            .unwrap()
    };
    let file = open();
    // Model a concurrent fork whose child has not yet reached exec.
    let duplicate = file.try_clone().unwrap();
    let lease = install::lock_adapter(file).unwrap();
    assert!(matches!(
        install::lock_adapter(open()),
        Err(fs::TryLockError::WouldBlock)
    ));
    drop(lease);
    let _again = install::lock_adapter(open()).expect("retry while the child is still alive");
    drop(duplicate);
}

struct FakeInstaller(bool);

impl install::Installer for FakeInstaller {
    fn install(&self, package: &Package, dir: &Path, _: &Progress) -> Result<(), Error> {
        let bin = dir.join(package.cli);
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        fs::write(&bin, "fixture only").unwrap();
        #[cfg(unix)]
        if package.pin == FIRECRAWL {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        }
        if package.pin == BLENDER {
            let interpreter = if cfg!(windows) {
                "Scripts/python.exe"
            } else {
                "bin/python"
            };
            let python = dir.join("tools/blender-mcp").join(interpreter);
            fs::create_dir_all(python.parent().unwrap()).unwrap();
            fs::write(python, "fixture").unwrap();
        }
        if self.0 {
            Ok(())
        } else {
            Err(Error::validation("fixture failure"))
        }
    }
}

#[test]
fn allowlist_tracks_catalog_pins_and_npm_integrity() {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    for service in store.catalog().services() {
        let entry = &service.entry;
        let expected = matches!(entry.id.as_str(), "playwright" | "chrome-devtools" | "my-chrome")
            || (entry.id == "firecrawl-local" && FIRECRAWL_SUPPORTED)
            || (entry.id == "blender" && MANAGED_BLENDER);
        assert_eq!(store.adapter_state(entry).installable(), expected);
        if !expected {
            assert!(store.install_adapter(&entry.id).is_err());
            continue;
        }
        let package = Package::for_entry(entry).unwrap();
        if package.pin == FIRECRAWL {
            assert_eq!(entry.version, "0.1.1");
            assert_eq!(package.lock.len(), 64);
        } else if package.pin == BLENDER {
            assert!(package.lock.lines().all(|line| line.contains("==")));
            assert!(package.lock.contains("pywin32=="));
        } else {
            let lock: serde_json::Value = serde_json::from_str(package.lock).unwrap();
            let (name, pin) = package.pin.rsplit_once('@').unwrap();
            assert_eq!(pin, entry.version);
            let packages = &lock["packages"];
            assert_eq!(packages[""]["dependencies"][name], pin);
            assert_eq!(packages[format!("node_modules/{name}")]["version"], pin);
            for (path, record) in packages.as_object().unwrap() {
                if path.is_empty() {
                    continue;
                }
                assert!(record["resolved"]
                    .as_str()
                    .unwrap()
                    .starts_with("https://registry.npmjs.org/"));
                assert!(record["integrity"].as_str().unwrap().starts_with("sha512-"));
                assert_ne!(record["hasInstallScript"], true);
            }
        }
        let mut custom = entry.clone();
        let Some(ServerTemplate::Stdio { args, .. }) = &mut custom.server else {
            unreachable!()
        };
        args[1] = "custom-package".into();
        assert!(!store.adapter_state(&custom).installable());
    }
    assert!(store.install_adapter("../folder").is_err());
    assert!(!home.path().join("plugin-adapters").exists());
    assert!(!store.store_path().exists());
}

#[test]
fn firecrawl_requires_explicit_install_and_never_uses_a_global_or_damaged_binary() {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let service = "firecrawl-local";
    let entry = store.catalog().get(service).unwrap();
    let save = || {
        store.save_account(
            service,
            "Reader",
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
            &[],
        )
    };
    let before = store.adapter_state(entry);
    assert!(!before.installed() && save().is_err());
    assert!(!store.store_path().exists() && !home.path().join("plugin-adapters").exists());
    if !FIRECRAWL_SUPPORTED {
        assert!(!before.installable());
        assert_eq!(
            before.missing_launcher(&FakeProgramLookup::empty()),
            Some("unsupported")
        );
        assert!(store
            .prepare_adapter(service, None, false, &FakeInstaller(true))
            .is_err());
        return;
    }
    let exe = std::env::current_exe().unwrap().with_file_name("eva");
    let companion = exe.to_str().unwrap();
    let installed = FakeProgramLookup::new(&[companion, service]);
    assert_eq!(before.missing_launcher(&installed), Some("cargo"));
    assert_eq!(before.launcher(), Some("cargo"));
    assert_eq!(
        before.missing_launcher(&FakeProgramLookup::new(&[companion, "cargo", "rustc"])),
        Some("cc")
    );
    store
        .prepare_adapter(service, None, false, &FakeInstaller(true))
        .unwrap();
    let account = save().unwrap();
    assert_eq!(account.enabled.eva, Some(false));
    assert!(account.read_only && store.set_read_only(&account.id, false).unwrap().read_only);
    assert!(account.has.is_empty() && account.allowed_tools.is_empty());
    assert_eq!(store.adapter_state(entry).launcher(), Some(service));
    let config = store.mcp_config(&account.id, &installed).unwrap();
    let TransportConfig::Stdio {
        command,
        args,
        env,
        secret_env,
    } = config.transport
    else {
        unreachable!()
    };
    assert_eq!(command, companion);
    assert_eq!(args, ["mcp", "firecrawl-local"]);
    assert_eq!(env["EVA_HOME"], home.path().to_str().unwrap());
    assert_eq!(env.len(), 1);
    assert!(secret_env.is_empty());
    let bin = firecrawl_program(home.path()).unwrap();
    // The test double has the right name and mode, but is no executable.
    // A real connection must reject it without trying a download.
    assert!(crate::firecrawl_local::Reader::open(home.path()).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let parent = home.path().join("plugin-adapters");
        let moved = home.path().join("moved");
        fs::rename(&parent, &moved).unwrap();
        std::os::unix::fs::symlink(&moved, &parent).unwrap();
        assert!(firecrawl_program(home.path()).is_none());
        fs::remove_file(&parent).unwrap();
        fs::rename(&moved, &parent).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(firecrawl_program(home.path()).is_none());
    }
    fs::remove_file(bin).unwrap();
    assert!(store.mcp_config(&account.id, &installed).is_err());
    assert!(!store.account(&account.id).unwrap().ready);
}

#[test]
fn repair_publishes_only_an_intact_replacement_and_preserves_every_account() {
    let home = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let service = "playwright";
    let entry = store.catalog().get(service).unwrap();
    let package = Package::for_entry(entry).unwrap();
    let mut ids = Vec::new();
    for label in ["Primary", "Other"] {
        let account = store
            .save_unassigned_account(service, label, &BTreeMap::new(), &BTreeMap::new())
            .unwrap();
        store.allow_tool(&account.id, "browser_snapshot").unwrap();
        store
            .set_omp_chat_tools(&account.id, &["browser_snapshot".into()])
            .unwrap();
        store
            .set_pi_chat_tools(&account.id, &["browser_snapshot".into()])
            .unwrap();
        ids.push(account.id);
    }
    let contents = fs::read(store.store_path()).unwrap();
    let prepare = |id: &str, repair, succeed| {
        store.prepare_adapter(service, Some(id), repair, &FakeInstaller(succeed))
    };
    assert!(prepare(service, false, true).is_err());
    prepare(&ids[0], false, true).unwrap();
    let first = package.installed(home.path()).unwrap();
    assert!(prepare(&ids[1], true, false).is_err());
    assert_eq!(package.installed(home.path()).unwrap(), first);
    // A disappeared account after the download also leaves the old copy selected.
    assert!(
        install::publish(&package, home.path(), &FakeInstaller(true), true, &Progress::default(), || Err(
            Error::no_account()
        ))
        .is_err()
    );
    assert_eq!(package.installed(home.path()).unwrap(), first);
    prepare(&ids[1], true, true).unwrap();
    assert_ne!(package.installed(home.path()).unwrap(), first);
    assert!(first.exists());
    let second = package.installed(home.path()).unwrap();
    let other = package.folder(home.path()).join("0000000000000000");
    fs::create_dir(&other).unwrap();
    prepare(&ids[0], true, true).unwrap();
    assert!(!first.exists());
    assert!(other.exists() && second.exists());
    assert_eq!(fs::read(store.store_path()).unwrap(), contents);
}

#[test]
fn offline_launch_uses_only_this_homes_adapter_preserving_flags_and_grants() {
    for service in ["playwright", "chrome-devtools", "blender"] {
        if service == "blender" && !MANAGED_BLENDER {
            continue;
        }
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("Eva home");
        let project = tempfile::tempdir().unwrap();
        let store = PluginStore::with_default_catalog(&dir, MemoryVault::new()).unwrap();
        let account = store
            .save_unassigned_account(service, "Demo", &BTreeMap::new(), &BTreeMap::new())
            .unwrap();
        store
            .set_enabled(
                &account.id,
                Some(Harness::Omp),
                Some(project.path()),
                true,
                false,
            )
            .unwrap();
        store
            .set_allowed_tools(&account.id, &["read_demo"])
            .unwrap();
        let original = fs::read(store.store_path()).unwrap();
        let entry = store.catalog().get(service).unwrap();
        let package = Package::for_entry(entry).unwrap();
        let programs = FakeProgramLookup::new(&["node"]);
        assert!(
            !store
                .test_account_ready(&account.id, &programs)
                .unwrap()
                .ready
        );
        assert!(store.mcp_config(&account.id, &programs).is_err());
        assert!(!dir.join("plugin-adapters").exists());
        let install = |repair, succeed| {
            store.prepare_adapter(service, Some(&account.id), repair, &FakeInstaller(succeed))
        };
        assert!(install(false, false).is_err());
        assert!(!store.adapter_state(entry).installed());
        assert_eq!(fs::read(store.store_path()).unwrap(), original);
        install(false, true).unwrap();
        // Reusing an installed adapter must not invoke even a failing installer.
        install(false, false).unwrap();
        let adapter = store.adapter_state(entry);
        assert!(adapter.installed());
        // There a browser plugin works in Eva's own browser, which comes with flags of its own.
        let own_browser = cfg!(target_os = "macos") && service != "blender";
        if own_browser {
            browser::tests::small_browser(&dir);
        }
        assert!(
            store
                .test_account_ready(&account.id, &programs)
                .unwrap()
                .ready
        );
        assert!(!store.adapter_state(entry).launcher().unwrap().contains('/'));
        let cfg = store.mcp_config(&account.id, &programs).unwrap();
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
        let Some(ServerTemplate::Stdio {
            args: original_args,
            ..
        }) = &entry.server
        else {
            unreachable!()
        };
        if service == "blender" {
            assert!(Path::new(&command).ends_with(package.cli));
            assert!(args.is_empty());
            assert!(adapter
                .missing_launcher(&FakeProgramLookup::empty())
                .is_none());
        } else {
            assert_eq!(command, "node");
            assert!(Path::new(&args[0]).ends_with(package.cli));
            let flags = original_args.len() - 1;
            assert_eq!(&args[1..flags], &original_args[2..]);
            assert_eq!(args.len(), flags + if own_browser { 3 } else { 0 });
            assert_eq!(
                adapter.missing_launcher(&FakeProgramLookup::empty()),
                Some("node")
            );
        }
        let rows = store
            .rows(project.path(), Harness::Omp, &BTreeSet::new())
            .unwrap();
        assert_eq!(rows[0].server.command, command);
        assert_eq!(rows[0].server.args, args);
        assert_eq!(fs::read(store.store_path()).unwrap(), original);
        let other =
            PluginStore::with_default_catalog(home.path().join("other"), MemoryVault::new())
                .unwrap();
        assert!(!other.adapter_state(entry).installed());
        fs::remove_file(package.installed(&dir).unwrap()).unwrap();
        assert!(!store.adapter_state(entry).installed());
        let all_launchers = FakeProgramLookup::new(&["node", "npx", "uv", "uvx", "git"]);
        assert!(store.mcp_config(&account.id, &all_launchers).is_err());
        assert!(
            !store
                .test_account_ready(&account.id, &all_launchers)
                .unwrap()
                .ready
        );
        assert_eq!(
            store
                .rows(project.path(), Harness::Omp, &BTreeSet::new())
                .unwrap()[0]
                .status,
            crate::RowStatus::Skipped
        );
        install(false, true).unwrap();
        assert!(store.adapter_state(entry).installed());
        fs::write(package.folder(&dir).join("active"), "../invalid/other").unwrap();
        assert!(!store.adapter_state(entry).installed());
    }
}

#[test]
fn playwright_keeps_its_output_files_in_evas_data_folder_not_the_project() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let store = PluginStore::with_default_catalog(home.path(), MemoryVault::new()).unwrap();
    let account = store
        .save_unassigned_account("playwright", "Browser", &BTreeMap::new(), &BTreeMap::new())
        .unwrap();
    store
        .set_enabled(&account.id, Some(Harness::Omp), Some(project.path()), true, false)
        .unwrap();
    store.prepare_adapter("playwright", Some(&account.id), false, &FakeInstaller(true)).unwrap();
    if cfg!(target_os = "macos") {
        browser::tests::small_browser(home.path());
    }
    let programs = FakeProgramLookup::new(&["node"]);
    let cfg = store.mcp_config(&account.id, &programs).unwrap();
    let TransportConfig::Stdio { env, .. } = cfg.transport else {
        unreachable!()
    };
    let out = PathBuf::from(env.get("PLAYWRIGHT_MCP_OUTPUT_DIR").expect("output dir env"));
    let expected_home = std::path::absolute(home.path()).unwrap();
    assert!(out.is_absolute(), "{out:?}");
    assert!(out.starts_with(&expected_home) && out != expected_home, "{out:?} vs {expected_home:?}");
    assert!(!out.starts_with(project.path()), "{out:?}");
    let rows = store.rows(project.path(), Harness::Omp, &BTreeSet::new()).unwrap();
    assert_eq!(rows[0].server.env.get("PLAYWRIGHT_MCP_OUTPUT_DIR").map(PathBuf::from), Some(out));
}

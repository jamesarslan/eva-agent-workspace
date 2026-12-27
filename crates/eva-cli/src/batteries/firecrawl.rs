//! Optional battery for the private, pinned Firecrawl Local (`0.1.1`) page reader.
//!
//! Reuses `eva_plugins`' locked `firecrawl-local` adapter and normal account/access APIs so Eva
//! can read one public page locally as Markdown without an API key, cloud fallback, raw MCP, or
//! Docker. Listing performs no network requests, subprocesses, or writes.

use super::{Battery, Offer, State};
use crate::plugin_bridge::EvaPluginPolicy;
use eva_plugins::firecrawl_local;
use eva_plugins::{PluginStore, ServiceEntry, Vault};
use std::collections::BTreeMap;
use std::path::Path;

const ID: &str = "firecrawl";
const NAME: &str = "Firecrawl Local";
const SERVICE: &str = "firecrawl-local";
const VERSION: &str = "0.1.1";
const ACCOUNT_LABEL: &str = "Reader";

const PART_ADAPTER: &str = "firecrawl-adapter";
const PART_ACCOUNT: &str = "firecrawl-account:";

const INSTALL_CMD: &str = "eva batteries install firecrawl";
const MISSING_CATALOG: &str = "This Eva build does not include Firecrawl Local 0.1.1.";
const UNSUPPORTED: &str = "Firecrawl Local 0.1.1 needs macOS or Linux (x86-64 or ARM64).";
const UNSUPPORTED_NEXT: &str =
    "Use Eva's built-in page reader, or add a hosted reader in Plugins.";
const WEB_OFF: &str = "Web tools are switched off in eva.toml.";
const WEB_OFF_NEXT: &str =
    "Remove `enabled = false` under [web] in eva.toml to use Firecrawl Local.";
const PLUGINS_LIMITED: &str =
    "Plugins for Eva are restricted by [agents.eva].plugins in eva.toml.";
const PLUGINS_LIMITED_NEXT: &str =
    "Check the account IDs allowed under [agents.eva].plugins in eva.toml.";

/// Small machine seam so tests never compile crates, touch PATH, or spawn host binaries.
trait Machine {
    fn supported(&self) -> bool;
    fn has_program(&self, name: &str) -> bool;
    fn install_adapter<V: Vault>(&self, store: &PluginStore<V>) -> Result<(), String>;
    fn probe_reader(&self, data: &Path) -> Result<(), String>;
}

struct SystemMachine;

impl Machine for SystemMachine {
    fn supported(&self) -> bool {
        true
    }

    fn has_program(&self, name: &str) -> bool {
        crate::program_lookup::find_program(name).is_some()
    }

    fn install_adapter<V: Vault>(&self, store: &PluginStore<V>) -> Result<(), String> {
        store.install_adapter(SERVICE).map_err(|e| e.to_string())
    }

    fn probe_reader(&self, data: &Path) -> Result<(), String> {
        firecrawl_local::Reader::open(data)
            .map(|_| ())
            .map_err(str::to_string)
    }
}

pub(super) fn look(data: &Path, runtime: &Path) -> Battery {
    match PluginStore::open_default(data) {
        Ok(store) => look_with(&store, runtime, &SystemMachine),
        Err(why) => battery(State::Missing, why.to_string(), None, None),
    }
}

pub(super) fn install(data: &Path, runtime: &Path, part: &mut dyn FnMut(String)) -> Result<(), String> {
    let store = PluginStore::open_default(data).map_err(|e| e.to_string())?;
    install_with(&store, runtime, &SystemMachine, part)
}

pub(super) fn check(data: &Path, runtime: &Path) -> Result<String, String> {
    let store = PluginStore::open_default(data).map_err(|e| e.to_string())?;
    check_with(&store, runtime, &SystemMachine)
}

pub(super) fn remove(data: &Path, part: &str) -> Result<(), String> {
    let store = PluginStore::open_default(data).map_err(|e| e.to_string())?;
    remove_with(&store, part)
}

fn missing_tools<'a>(entry: &'a ServiceEntry, machine: &impl Machine) -> Vec<&'a str> {
    entry
        .needs()
        .iter()
        .map(String::as_str)
        .filter(|name| !machine.has_program(name))
        .collect()
}

fn missing_tools_message(missing: &[&str]) -> (String, String) {
    let list = match missing {
        [] => String::new(),
        [one] => (*one).to_string(),
        [first, second] => format!("{first} and {second}"),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    };
    let needs_rust = missing.iter().any(|t| matches!(*t, "cargo" | "rustc"));
    let needs_cc = missing.contains(&"cc");
    let next = match (needs_rust, needs_cc) {
        (true, true) => format!(
            "Install Rust 1.89+ (https://rustup.rs/) and a C compiler (cc), then run: {INSTALL_CMD}"
        ),
        (true, false) => {
            format!("Install Rust 1.89+ (https://rustup.rs/), then run: {INSTALL_CMD}")
        }
        (false, true) => format!(
            "Install a C compiler (Xcode Command Line Tools on macOS, or your Linux C build tools), then run: {INSTALL_CMD}"
        ),
        (false, false) => format!("Install {list}, then run: {INSTALL_CMD}"),
    };
    (
        format!("Firecrawl Local {VERSION} needs {list} on this computer."),
        next,
    )
}

fn battery(
    state: State,
    about: impl Into<String>,
    offer: Option<Offer>,
    next: Option<String>,
) -> Battery {
    Battery {
        id: ID,
        name: NAME,
        state,
        about: about.into(),
        offer,
        next,
    }
}

fn catalog_entry<V: Vault>(store: &PluginStore<V>) -> Option<&ServiceEntry> {
    store.catalog().get(SERVICE).filter(|e| e.version == VERSION)
}

/// Listing, installation and the version check must agree about account access.
/// Only a new account is opened. Existing settings and permissions stay as they are.
struct Plan {
    build: bool,
    connect: bool,
}

fn inspect<V: Vault>(store: &PluginStore<V>, runtime: &Path, machine: &impl Machine) -> Result<Plan, Battery> {
    let unavailable = |why: String| battery(State::Missing, why, None, None);
    let entry = catalog_entry(store).ok_or_else(|| battery(State::Never, MISSING_CATALOG, None, None))?;
    let adapter = store.adapter_state(entry);
    if !machine.supported() || !adapter.installable() {
        return Err(battery(State::Never, UNSUPPORTED, None, Some(UNSUPPORTED_NEXT.into())));
    }
    let policy = EvaPluginPolicy::read(store.data_dir(), runtime).map_err(unavailable)?;
    if !policy.web_enabled {
        return Err(battery(State::Missing, WEB_OFF, None, Some(WEB_OFF_NEXT.into())));
    }
    let records = store.account_records().map_err(|why| unavailable(why.to_string()))?;
    let mut accounts = records.iter().filter(|a| a.service == SERVICE).peekable();
    let connect = accounts.peek().is_none();
    if connect {
        if !policy.allows(None) {
            return Err(battery(State::Missing, PLUGINS_LIMITED, None, Some(PLUGINS_LIMITED_NEXT.into())));
        }
    } else {
        let mut allowed = accounts.filter(|a| policy.allows(Some(&a.id))).peekable();
        if allowed.peek().is_none() {
            return Err(battery(State::Missing, PLUGINS_LIMITED, None, Some(PLUGINS_LIMITED_NEXT.into())));
        }
        let usable = allowed.any(|a| {
            a.enabled.eva != Some(false) && a.enabled.includes("eva", None)
                && a.access.offers_read(firecrawl_local::READ)
        });
        if !usable {
            return Err(battery(State::Missing, "Firecrawl Local is off for Eva.", None,
                Some("Check account sharing and page reading access in Plugins.".into())));
        }
    }
    let build = !adapter.installed();
    if build {
        let missing = missing_tools(entry, machine);
        if !missing.is_empty() {
            let (about, next) = missing_tools_message(&missing);
            return Err(battery(State::Missing, about, None, Some(next)));
        }
    }
    Ok(Plan { build, connect })
}

fn look_with<V: Vault>(store: &PluginStore<V>, runtime: &Path, machine: &impl Machine) -> Battery {
    let plan = match inspect(store, runtime, machine) {
        Ok(plan) => plan,
        Err(row) => return row,
    };
    let about = "Read a public page as Markdown on this computer without an API key.";
    let what = if plan.build {
        format!("Build Firecrawl Local {VERSION} (AGPL-3.0) from crates.io with Cargo")
    } else if plan.connect {
        format!("Connect the installed Firecrawl Local {VERSION} reader to Eva")
    } else {
        return battery(State::Ready, about, None, None);
    };
    battery(State::Missing, about, Some(Offer { what, megabytes: None }), None)
}

fn install_with<V: Vault>(
    store: &PluginStore<V>,
    runtime: &Path,
    machine: &impl Machine,
    part: &mut dyn FnMut(String),
) -> Result<(), String> {
    let plan = || inspect(store, runtime, machine).map_err(|row| row.detail());
    let mut wanted = plan()?;
    if wanted.build {
        let may_connect = wanted.connect;
        machine.install_adapter(store)?;
        part(PART_ADAPTER.into());
        // A build can take minutes. Recheck access and newly added accounts.
        wanted = plan()?;
        if wanted.connect && !may_connect {
            return Err("The reader account was removed during setup. Eva left it disconnected.".into());
        }
        if wanted.build {
            return Err("The Firecrawl Local build did not produce a usable reader.".into());
        }
    }
    if wanted.connect {
        let account = store
            .add_first_connection(SERVICE, ACCOUNT_LABEL, &BTreeMap::new())
            .map_err(|e| e.to_string())?;
        part(format!("{PART_ACCOUNT}{}", account.id));
        store.open_connection(&account.id).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn check_with<V: Vault>(store: &PluginStore<V>, runtime: &Path, machine: &impl Machine) -> Result<String, String> {
    let row = look_with(store, runtime, machine);
    if row.state != State::Ready {
        return Err(if row.offer.is_some() {
            format!("Set up Firecrawl Local first with `{INSTALL_CMD}`.")
        } else {
            row.detail()
        });
    }
    machine.probe_reader(store.data_dir())?;
    Ok(format!("Local reader {VERSION} passed its version check."))
}

enum Part<'a> {
    Adapter,
    Account(&'a str),
}

fn is_account_id(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_part(part: &str) -> Result<Part<'_>, String> {
    if part == PART_ADAPTER {
        return Ok(Part::Adapter);
    }
    if let Some(id) = part.strip_prefix(PART_ACCOUNT) {
        if is_account_id(id) {
            return Ok(Part::Account(id));
        }
    }
    Err("Refused to remove an unrecognized Firecrawl Local install record.".into())
}

fn remove_with<V: Vault>(store: &PluginStore<V>, part: &str) -> Result<(), String> {
    match parse_part(part)? {
        Part::Account(id) => {
            let records = store.account_records().map_err(|e| e.to_string())?;
            let Some(record) = records.into_iter().find(|rec| rec.id == id) else {
                return Ok(());
            };
            if record.service != SERVICE {
                return Err(
                    "Refused to remove an account that does not belong to Firecrawl Local.".into(),
                );
            }
            store
                .delete_account(id)
                .map(|_| ())
                .map_err(|e| e.to_string())
        }
        Part::Adapter => {
            // The binary is shared by every account, even one added after setup.
            if store.account_records().map_err(|e| e.to_string())?.iter().any(|a| a.service == SERVICE) {
                return Ok(());
            }
            let Some(entry) = catalog_entry(store) else {
                return Ok(());
            };
            if !store.adapter_state(entry).installed() {
                return Ok(());
            }
            store.remove_adapter(SERVICE).map_err(|e| e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::CONFIG_FILE_NAME as EVA_CONFIG;
    use eva_plugins::access::{Access, Rule};
    use std::fs;
    use eva_plugins::known::AccessChange;
    use eva_plugins::{MemoryVault, OnlyFor};
    use ring::digest::{Context, SHA256};
    use std::cell::Cell;
    use std::collections::BTreeSet;

    /// Matches `eva_plugins::adapter::Package::firecrawl` lock hash for `0.1.1`.
    const FIRECRAWL_LOCK: &str =
        "85fad694d1bbdf08fa2ebe1371a9b8072c017243da4eaeef688aa6e509168162";

    fn store_in(dir: &Path) -> PluginStore<MemoryVault> {
        PluginStore::with_default_catalog(dir, MemoryVault::new()).unwrap()
    }

    fn host_supports_firecrawl(store: &PluginStore<MemoryVault>) -> bool {
        let entry = catalog_entry(store).unwrap();
        store.adapter_state(entry).installable()
    }

    /// Writes a minimal private adapter layout matching `eva_plugins::adapter::Package::firecrawl`
    /// without invoking Cargo or network access.
    fn write_adapter_fixture(home: &Path) {
        let mut ctx = Context::new(&SHA256);
        ctx.update(VERSION.as_bytes());
        ctx.update(FIRECRAWL_LOCK.as_bytes());
        let digest = ctx.finish();
        let key: String = digest
            .as_ref()
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        let active = "0123456789abcdef";
        let root = home.join("plugin-adapters").join(key);
        let dir = root.join(active);
        let bin_dir = dir.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(root.join("install.lock"), "").unwrap();
        fs::write(dir.join(".eva-adapter"), active).unwrap();
        let binary = bin_dir.join(SERVICE);
        fs::write(&binary, "fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        }
        fs::write(root.join("active"), active).unwrap();
    }

    enum InstallBehavior {
        Fixture,
        Fail(&'static str),
        FixtureThenBlockStore,
    }

    struct FakeMachine {
        supported: bool,
        tools: BTreeSet<&'static str>,
        install: InstallBehavior,
        probe: Result<(), &'static str>,
        install_calls: Cell<usize>,
        probe_calls: Cell<usize>,
    }

    impl FakeMachine {
        fn ready() -> Self {
            Self {
                supported: true,
                tools: BTreeSet::from(["cargo", "rustc", "cc"]),
                install: InstallBehavior::Fixture,
                probe: Ok(()),
                install_calls: Cell::new(0),
                probe_calls: Cell::new(0),
            }
        }
    }

    impl Machine for FakeMachine {
        fn supported(&self) -> bool {
            self.supported
        }

        fn has_program(&self, name: &str) -> bool {
            self.tools.contains(name)
        }

        fn install_adapter<V: Vault>(&self, store: &PluginStore<V>) -> Result<(), String> {
            self.install_calls.set(self.install_calls.get() + 1);
            match self.install {
                InstallBehavior::Fixture => {
                    write_adapter_fixture(store.data_dir());
                    Ok(())
                }
                InstallBehavior::Fail(msg) => Err(msg.into()),
                InstallBehavior::FixtureThenBlockStore => {
                    write_adapter_fixture(store.data_dir());
                    fs::create_dir_all(store.data_dir().join(".integrations.lock")).unwrap();
                    Ok(())
                }
            }
        }

        fn probe_reader(&self, _data: &Path) -> Result<(), String> {
            self.probe_calls.set(self.probe_calls.get() + 1);
            self.probe.map_err(str::to_string)
        }
    }

    #[test]
    fn unsupported_platform_reports_never_and_refuses_install_and_check() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        let machine = FakeMachine {
            supported: false,
            ..FakeMachine::ready()
        };

        let shown = look_with(&store, dir.path(), &machine);
        assert_eq!((shown.id, shown.name, shown.state), (ID, NAME, State::Never));
        assert!(shown.offer.is_none() && shown.next.is_some());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let mut parts = Vec::new();
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(parts.is_empty());
        assert_eq!(machine.install_calls.get(), 0);
        assert!(check_with(&store, dir.path(), &machine).is_err());
        assert_eq!(machine.probe_calls.get(), 0);
    }

    #[test]
    fn missing_tools_reports_clear_status_without_offer_or_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }

        let none = FakeMachine {
            tools: BTreeSet::new(),
            ..FakeMachine::ready()
        };
        let shown = look_with(&store, dir.path(), &none);
        assert_eq!(shown.state, State::Missing);
        assert!(shown.offer.is_none());
        assert!(shown.about.contains("cargo, rustc and cc"), "{}", shown.about);
        assert!(shown.next.as_deref().unwrap().contains("rustup.rs"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let mut parts = Vec::new();
        assert!(install_with(&store, dir.path(), &none, &mut |p| parts.push(p)).is_err());
        assert!(parts.is_empty());
        assert_eq!(none.install_calls.get(), 0);

        let no_cc = FakeMachine {
            tools: BTreeSet::from(["cargo", "rustc"]),
            ..FakeMachine::ready()
        };
        let shown = look_with(&store, dir.path(), &no_cc);
        assert_eq!(shown.state, State::Missing);
        assert!(shown.offer.is_none());
        assert!(shown.about.contains("cc"), "{}", shown.about);
        assert!(shown.next.as_deref().unwrap().contains("C compiler"));
    }

    #[test]
    fn install_check_and_remove_round_trip_and_idempotency() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }
        let machine = FakeMachine::ready();

        let before = look_with(&store, dir.path(), &machine);
        assert_eq!(before.state, State::Missing);
        assert!(before.offer.is_some());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let mut parts = Vec::new();
        install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0], PART_ADAPTER);
        let account_id = parts[1].strip_prefix(PART_ACCOUNT).unwrap().to_string();
        assert!(is_account_id(&account_id));
        assert_eq!(machine.install_calls.get(), 1);

        let account = store.account(&account_id).unwrap();
        assert_eq!(account.service, SERVICE);
        assert!(account.ready && account.read_only);
        assert_eq!(account.enabled.eva, Some(true));
        assert!(!account.enabled.paused && account.enabled.only_for.is_none());
        assert!(account.enabled.harnesses.is_empty());
        assert!(account.enabled.omp_chat_tools.is_empty());
        assert!(account.enabled.pi_chat_tools.is_empty());
        assert!(account.enabled.codex_chat_tools.is_empty());
        assert!(account.enabled.claude_chat_tools.is_empty());
        assert!(account.enabled.follows.is_empty());
        assert_eq!(account.access, Access::reading());

        let ready = look_with(&store, dir.path(), &machine);
        assert_eq!(ready.state, State::Ready);
        assert!(ready.offer.is_none());

        let said = check_with(&store, dir.path(), &machine).unwrap();
        assert!(said.contains(VERSION), "{said}");
        assert_eq!(machine.probe_calls.get(), 1);

        let broken = FakeMachine {
            probe: Err("bad version"),
            ..FakeMachine::ready()
        };
        assert_eq!(check_with(&store, dir.path(), &broken).unwrap_err(), "bad version");

        // Real local reader rejects the non-executable text fixture without network calls.
        assert!(firecrawl_local::Reader::open(dir.path()).is_err());

        // Second install is a no-op with no extra receipts or duplicate accounts.
        let mut again = Vec::new();
        install_with(&store, dir.path(), &machine, &mut |p| again.push(p)).unwrap();
        assert!(again.is_empty());
        assert_eq!(machine.install_calls.get(), 1);
        assert_eq!(store.account_records().unwrap().len(), 1);

        // Remove last part first, then repeat both removes safely.
        remove_with(&store, &parts[1]).unwrap();
        remove_with(&store, &parts[0]).unwrap();
        assert!(store.account_records().unwrap().is_empty());
        assert!(!store.adapter_state(catalog_entry(&store).unwrap()).installed());

        remove_with(&store, &parts[1]).unwrap();
        remove_with(&store, &parts[0]).unwrap();
    }

    #[test]
    fn preserves_manual_install_and_existing_account_access_without_broadening() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }

        // Case A: adapter already installed manually; no build tools needed to connect an account.
        write_adapter_fixture(dir.path());
        let no_tools = FakeMachine {
            tools: BTreeSet::new(),
            ..FakeMachine::ready()
        };
        let shown = look_with(&store, dir.path(), &no_tools);
        assert_eq!(shown.state, State::Missing);
        assert!(shown.offer.is_some());

        let mut parts = Vec::new();
        install_with(&store, dir.path(), &no_tools, &mut |p| parts.push(p)).unwrap();
        assert_eq!(parts.len(), 1);
        assert!(parts[0].starts_with(PART_ACCOUNT));
        assert_eq!(no_tools.install_calls.get(), 0);

        remove_with(&store, &parts[0]).unwrap();
        assert!(
            store.adapter_state(catalog_entry(&store).unwrap()).installed(),
            "manual adapter must stay installed"
        );

        // Case B: manual account with narrower access (Ask + only_for eva) while adapter is absent.
        let manual = store
            .add_first_connection(SERVICE, "Manual", &BTreeMap::new())
            .unwrap();
        store
            .set_account_engines(&manual.id, true, &BTreeSet::new())
            .unwrap();
        let only_eva = OnlyFor::Agents(vec!["eva".into()]);
        store
            .set_only_for(&manual.id, Some(only_eva.clone()))
            .unwrap();
        store.remove_adapter(SERVICE).unwrap();

        let machine = FakeMachine::ready();
        let mut parts = Vec::new();
        install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).unwrap();
        assert_eq!(parts, [PART_ADAPTER]);
        assert_eq!(store.account_records().unwrap().len(), 1);

        let after = store.account(&manual.id).unwrap();
        assert_eq!(after.access, Access::default(), "must not broaden Ask to Allow");
        assert_eq!(after.enabled.only_for, Some(only_eva));

        remove_with(&store, PART_ADAPTER).unwrap();
        assert!(store.account(&manual.id).unwrap().ready, "manual account still works");
        assert!(store.adapter_state(catalog_entry(&store).unwrap()).installed());
    }

    #[test]
    fn cli_guidance_follows_connected_reader_and_documentation_permissions() {
        use crate::harness_cmd::HarnessCommonArgs;
        use crate::plugin_bridge::PluginBridge;

        let dir = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }
        let prompt = |no_web| {
            let args = HarnessCommonArgs { no_web, ..Default::default() };
            PluginBridge::from_cli(dir.path().into(), runtime.path(), &args)
                .unwrap().and_then(|b| b.catalogue_prompt_section()).unwrap_or_default()
        };
        install_with(&store, runtime.path(), &FakeMachine::ready(), &mut |_| ()).unwrap();
        let reader = store.account_records().unwrap().remove(0);
        assert!(prompt(false).contains(firecrawl_local::READ));
        assert!(!prompt(false).contains("query-docs"));
        assert!(prompt(true).is_empty());

        let docs = store.add_first_connection("context7", "Docs", &BTreeMap::new()).unwrap();
        store.open_connection(&docs.id).unwrap();
        assert!(prompt(false).contains("resolve-library-id, then query-docs"));
        let config = runtime.path().join(EVA_CONFIG);
        fs::write(&config, format!("[agents.eva]\nplugins = [\"{}\"]", reader.id)).unwrap();
        assert!(!prompt(false).contains("query-docs"));
        assert!(prompt(false).contains(firecrawl_local::READ));
        fs::write(dir.path().join(EVA_CONFIG), "[agents.eva]\nplugins = []").unwrap();
        assert!(prompt(false).is_empty());
        fs::remove_file(dir.path().join(EVA_CONFIG)).unwrap();
        fs::write(&config, "[web]\nenabled = false").unwrap();
        assert!(!prompt(false).contains(firecrawl_local::READ));
        fs::remove_file(&config).unwrap();
        let off = |tool: &str| AccessChange {
            tools: BTreeMap::from([(tool.into(), Some(Rule::Off))]),
            ..AccessChange::default()
        };
        store.change_access(&reader.id, &off(firecrawl_local::READ)).unwrap();
        store.change_access(&docs.id, &off("query-docs")).unwrap();
        assert!(!prompt(false).contains(firecrawl_local::READ));
        assert!(!prompt(false).contains("query-docs"));
    }

    #[test]
    fn removing_firecrawl_keeps_a_reader_shared_by_another_account() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }
        let mut parts = Vec::new();
        install_with(&store, dir.path(), &FakeMachine::ready(), &mut |p| parts.push(p)).unwrap();
        let manual = store.save_unassigned_account(SERVICE, "Second", &BTreeMap::new(), &BTreeMap::new()).unwrap();
        for part in parts.iter().rev() {
            remove_with(&store, part).unwrap();
        }
        let kept = store.account(&manual.id).unwrap();
        assert!(kept.ready && kept.enabled.eva == Some(false));
        assert_eq!(store.account_records().unwrap().len(), 1);
        assert!(store.adapter_state(catalog_entry(&store).unwrap()).installed());
    }

    #[test]
    fn malformed_or_restricted_settings_cannot_create_a_reader_in_a_legacy_store() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }
        let machine = FakeMachine::ready();
        let cfg = runtime.path().join(EVA_CONFIG);
        for settings in [
            "broken = ",
            "[web]\nenabled = 'false'",
            "[web]\nenabled = false",
            "[agents.eva]\nplugins = []",
            "[agents.eva]\nplugins = 'all'",
            "[agents.eva]\nplugins = ['all', 0]",
            "[agents.eva]\nplugins = ['firecrawl-local']",
        ] {
            fs::write(&cfg, settings).unwrap();
            assert!(look_with(&store, runtime.path(), &machine).offer.is_none(), "{settings}");
            assert!(install_with(&store, runtime.path(), &machine, &mut |_| unreachable!()).is_err());
            assert!(check_with(&store, runtime.path(), &machine).is_err());
        }
        fs::remove_file(&cfg).unwrap();
        fs::create_dir(&cfg).unwrap();
        assert!(look_with(&store, runtime.path(), &machine).offer.is_none());
        assert_eq!((machine.install_calls.get(), machine.probe_calls.get()), (0, 0));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn never_enables_disabled_account_or_disabled_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }
        let machine = FakeMachine::ready();

        // Disabled [web] setting in eva.toml.
        let cfg = dir.path().join(EVA_CONFIG);
        fs::write(&cfg, "[web]\nenabled = false\n").unwrap();
        let shown = look_with(&store, dir.path(), &machine);
        assert_eq!(shown.state, State::Missing);
        assert!(shown.offer.is_none());
        let mut parts = Vec::new();
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(parts.is_empty());
        assert_eq!(fs::read_to_string(&cfg).unwrap(), "[web]\nenabled = false\n");

        // Restricted [agents.eva].plugins in eva.toml.
        fs::write(&cfg, "[agents.eva]\nplugins = []\n").unwrap();
        let shown = look_with(&store, dir.path(), &machine);
        assert_eq!(shown.state, State::Missing);
        assert!(shown.offer.is_none());
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(parts.is_empty());
        fs::remove_file(&cfg).unwrap();

        // Install cleanly, then verify every disabled account mode is respected.
        write_adapter_fixture(dir.path());
        let account = store
            .add_first_connection(SERVICE, "Reader", &BTreeMap::new())
            .unwrap();
        // Default firecrawl-local save has eva = Some(false).
        assert_eq!(look_with(&store, dir.path(), &machine).state, State::Missing);
        assert!(look_with(&store, dir.path(), &machine).offer.is_none());
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(check_with(&store, dir.path(), &machine).is_err());
        assert_eq!(store.account(&account.id).unwrap().enabled.eva, Some(false));

        // Open for Eva, then pause it.
        store.open_connection(&account.id).unwrap();
        store.set_paused(&account.id, true).unwrap();
        assert!(look_with(&store, dir.path(), &machine).offer.is_none());
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(check_with(&store, dir.path(), &machine).is_err());
        assert!(store.account(&account.id).unwrap().enabled.paused);

        // Unpause, then restrict to another agent.
        store.set_paused(&account.id, false).unwrap();
        store
            .set_only_for(&account.id, Some(OnlyFor::Agents(vec!["scout".into()])))
            .unwrap();
        assert!(look_with(&store, dir.path(), &machine).offer.is_none());
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(check_with(&store, dir.path(), &machine).is_err());

        // Open to Eva again, then explicitly switch off firecrawl_read_page.
        store.set_only_for(&account.id, None).unwrap();
        let off = AccessChange {
            tools: BTreeMap::from([(firecrawl_local::READ.into(), Some(Rule::Off))]),
            ..AccessChange::default()
        };
        store.change_access(&account.id, &off).unwrap();
        assert!(look_with(&store, dir.path(), &machine).offer.is_none());
        assert!(install_with(&store, dir.path(), &machine, &mut |p| parts.push(p)).is_err());
        assert!(check_with(&store, dir.path(), &machine).is_err());
        assert!(parts.is_empty());
    }

    #[test]
    fn partial_failure_records_obtained_bits_and_remove_validates_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_in(dir.path());
        if !host_supports_firecrawl(&store) {
            return;
        }

        // Adapter install failure emits no receipt.
        let fail = FakeMachine {
            install: InstallBehavior::Fail("build failed"),
            ..FakeMachine::ready()
        };
        let mut parts = Vec::new();
        assert!(install_with(&store, dir.path(), &fail, &mut |p| parts.push(p)).is_err());
        assert!(parts.is_empty());

        // Adapter succeeds, account creation fails -> adapter receipt already emitted and removable.
        let partial = FakeMachine {
            install: InstallBehavior::FixtureThenBlockStore,
            ..FakeMachine::ready()
        };
        assert!(install_with(&store, dir.path(), &partial, &mut |p| parts.push(p)).is_err());
        assert_eq!(parts, [PART_ADAPTER]);
        fs::remove_dir(dir.path().join(".integrations.lock")).unwrap();
        remove_with(&store, PART_ADAPTER).unwrap();
        assert!(!store.adapter_state(catalog_entry(&store).unwrap()).installed());

        // Ownership validation: refuse unrelated service account and malformed receipts.
        let unrelated = store
            .save_account("free-search", "Pages", &BTreeMap::new(), &BTreeMap::new(), None, &[])
            .unwrap();
        let wrong_service = format!("{PART_ACCOUNT}{}", unrelated.id);
        assert!(remove_with(&store, &wrong_service).is_err());
        assert!(store.account(&unrelated.id).is_ok());

        let eva_toml = dir.path().join(EVA_CONFIG);
        fs::write(&eva_toml, "").unwrap();
        for bad in [
            "firecrawl-unknown",
            PART_ACCOUNT,
            "firecrawl-account:../eva.toml",
            "firecrawl-account:0123456789ABCDEF",
            "firecrawl-account:short",
        ] {
            assert!(remove_with(&store, bad).is_err(), "{bad} should be refused");
        }
        assert!(eva_toml.is_file());
    }
}

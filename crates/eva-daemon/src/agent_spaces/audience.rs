//! Who may use one plugin account: every agent, some agents, or a single chat.
//!
//! The choice is saved with the account. It can only take an account away from an agent, so every
//! other limit of that agent still counts.

use std::path::Path;

use crate::config::PluginSelection;

/// Take out the accounts that are off, or that belong to other agents or to another chat.
/// Accounts Eva cannot read are open to nobody.
pub(crate) fn limit(policy: PluginSelection, data_dir: &Path, agent: &str, chat: Option<&str>) -> PluginSelection {
    if matches!(policy, PluginSelection::None) || !data_dir.join(eva_plugins::STORE_FILE).exists() {
        return policy;
    }
    let accounts = eva_plugins::PluginStore::with_default_catalog(data_dir, eva_plugins::UnavailableVault)
        .and_then(|store| store.account_records());
    let Ok(accounts) = accounts else { return PluginSelection::None };
    let closed: Vec<String> = accounts.into_iter().filter(|a| !a.enabled.includes(agent, chat)).map(|a| a.id).collect();
    if closed.is_empty() { policy } else { PluginSelection::Except { policy: Box::new(policy), closed } }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_plugins::{MemoryVault, OnlyFor, PluginStore};
    use std::collections::BTreeMap;

    #[test]
    fn an_account_stays_with_its_agents_or_its_chat() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path();
        assert_eq!(limit(PluginSelection::All, dir, "eva", None), PluginSelection::All);
        let store = PluginStore::with_default_catalog(dir, MemoryVault::new()).unwrap();
        let save = |label: &str| store.save_unassigned_account("playwright", label, &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
        let (all, some, chat, off) = (save("All"), save("Some"), save("Chat"), save("Off"));
        assert_eq!(limit(PluginSelection::All, dir, "eva", None), PluginSelection::All);
        store.set_only_for(&some, Some(OnlyFor::Agents(vec!["demo".into()]))).unwrap();
        store.set_only_for(&chat, Some(OnlyFor::Chat { agent: "eva".into(), thread: "t1".into() })).unwrap();
        store.set_paused(&off, true).unwrap();
        let open = |agent: &str, thread: Option<&str>| -> Vec<bool> {
            let policy = limit(PluginSelection::All, dir, agent, thread);
            [&all, &some, &chat, &off].iter().map(|id| policy.allows_account(id)).collect()
        };
        assert_eq!(open("eva", None), [true, false, false, false]);
        assert_eq!(open("eva", Some("t1")), [true, false, true, false]);
        assert_eq!(open("eva", Some("t2")), [true, false, false, false]);
        assert_eq!(open("demo", Some("t1")), [true, true, false, false]);
        // The agent's own list still decides, and a chat can only narrow the rest.
        let own = limit(PluginSelection::Accounts(vec![some.clone(), off.clone()]), dir, "demo", None);
        assert!(own.allows_account(&some) && !own.allows_account(&off) && !own.allows_account(&all));
        assert_eq!(limit(PluginSelection::All, dir, "eva", None).within(Some(&[some.clone()])), PluginSelection::None);
        assert!(own.allows_custom(&some) && limit(PluginSelection::All, dir, "eva", None).allows_custom("docs"));

        // A limit that Eva cannot read leaves nobody.
        let file = dir.join(eva_plugins::STORE_FILE);
        let text = std::fs::read_to_string(&file).unwrap().replace("\"agents\"", "\"groups\"");
        std::fs::write(&file, text).unwrap();
        assert_eq!(open("demo", None), [true, false, false, false]);
        std::fs::write(&file, "{").unwrap();
        assert_eq!(limit(PluginSelection::All, dir, "eva", None), PluginSelection::None);
        std::fs::remove_file(&file).unwrap();
    }
}

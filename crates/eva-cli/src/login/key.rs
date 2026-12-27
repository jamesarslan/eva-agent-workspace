//! A key of a service. It is asked for hidden, checked once with the service that gave it, and
//! kept at once. It is never shown and never sent anywhere else. Which model answers is asked
//! afterwards: whoever leaves that list keeps the key.

use super::{bad, one_of, Done, Place};
use crate::chat::commands::eva::{wait, wait_or_leave};
use crate::lanes_cmd::{self, AddKeySource};
use crate::{base, ConfiguredLane};
use eva_doctor::LaneKeySource;
use eva_endpoints::{can_chat, KeyTrouble, ModelFacts};
use eva_plugins::openrouter::{is_key, random};
use crate::front::models::SHOW;
use eva_plugins::sign_ins::{is_plan_token, service_of, Service, DEEPSEEK, SERVICES};
use eva_plugins::{is_headless_vault_error, FileVault, Vault, FILE_VAULT_NAME, VAULT_SERVICE};
use eva_tui::{Choice, Keys, Paint, Screen};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;

/// Said to somebody who pasted the token of a plan.
pub(super) fn plan_token(place: &Place) -> String {
    format!("That is the token of a Claude plan. It belongs to Claude Code, so Eva does not take it. {} uses the plan.", place.command("login claude"))
}
const NOT_KEPT: &str = "Nothing was kept.";

type Models = Vec<(String, ModelFacts)>;

/// Where a new key goes. It is known before anybody signs in anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Store {
    /// The running Eva keeps it herself.
    #[cfg(feature = "full")]
    Eva,
    System,
    /// A file, because there is no key store that opens and the person said yes to it.
    File,
}

impl Store {
    /// Where the key is, for the person.
    pub(super) fn words(self, place: &Place) -> String {
        match self {
            #[cfg(feature = "full")]
            Self::Eva => "The running Eva keeps the key.".into(),
            Self::System => "The key is in the key store of this computer.".into(),
            Self::File => format!("The key is in {}, a file for you alone.", place.data.join(FILE_VAULT_NAME).display()),
        }
    }
}

/// Find out where a key can be kept, and ask when it is only a file. `None` when the person wants none.
pub(super) fn store<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place) -> io::Result<Option<Store>> {
    #[cfg(feature = "full")]
    if on_this_computer_eva(place).is_some() {
        return Ok(Some(Store::Eva));
    }
    let (here, data) = (Arc::clone(&place.here), place.data.clone());
    let there = wait_or_leave(screen, "Looking for the key store", move || here.vault(&data).has(VAULT_SERVICE, "lane:nobody"))?;
    match there {
        Some(Err(why)) if is_headless_vault_error(&why) => {}
        Some(_) => return Ok(Some(Store::System)),
        None => return Ok(None),
    }
    if place.data.join(FILE_VAULT_NAME).exists() {
        return Ok(Some(Store::File));
    }
    let rows = [("Keep keys in a file", "in the folder of Eva, for you alone"), ("Do not keep a key", "Nothing changes")];
    let taken = one_of(screen, "No key store opens here, as is usual over SSH and on a server.", &rows)?;
    Ok((taken == Some(0)).then_some(Store::File))
}

/// The models here that a service answers.
pub(super) fn here(place: &Place, address: &str) -> Vec<ConfiguredLane> {
    let of_it = |lane: &ConfiguredLane| lane.kind == "openai" && lane.reach.base_url.trim_end_matches('/') == address;
    crate::front::models::lanes(&place.data).into_iter().filter(of_it).collect()
}

fn key_of(lanes: &[ConfiguredLane]) -> Option<LaneKeySource> {
    lanes.iter().find_map(|lane| lane.key_spec.as_ref()).map(|spec| spec.source.clone())
}

/// `service` is the row that was taken, `given` a key that was pasted into the list.
pub(super) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, service: Option<&'static Service>, given: Option<String>) -> io::Result<Done> {
    let mut agreed = false;
    if let (Some(service), None) = (service, &given) {
        if let Some(source) = key_of(&here(place, service.address)) {
            let rows = [("Choose one of its models", ""), ("Put in another key", "it takes the place of this one"), ("Take it away", "with its models here")];
            match one_of(screen, &format!("{} has a key here.", service.name), &rows)? {
                Some(0) => return more(screen, place, service, &source),
                Some(1) => agreed = true,
                Some(_) => return take_away(screen, place, service),
                None => return Ok(Done::Back),
            }
        }
    }
    let Some(store) = store(screen, place)? else { return Ok(Done::Back) };
    let mut given = given;
    let mut told = None;
    loop {
        if let Some(one) = service.and_then(super::row_of).filter(|one| told != Some(one.id)) {
            told = Some(one.id);
            super::note(screen, one)?;
        }
        let key = match given.take() {
            Some(key) => key,
            None => {
                let question = match service {
                    Some(service) => format!("Paste your key of {}. It stays hidden. You make one at {}", service.name, service.page),
                    None => "Paste your key. It stays hidden, and Eva finds out whose it is.".into(),
                };
                match screen.ask_secret(&question)? {
                    Choice::Made(key) => key,
                    _ => return Ok(Done::Back),
                }
            }
        };
        if super::looks_like_unambiguous_file_path(&key) {
            screen.say("That looks like a file path, not an API key. Paste the key itself, or use eva lanes add with --key-file.", Paint::bad)?;
            continue;
        }
        if is_plan_token(&key) {
            return bad(screen, &plan_token(place));
        }
        if !is_key(&key) {
            screen.say("That is not a key. Copy it again, without spaces.", Paint::bad)?;
            continue;
        }
        let service = match whose(screen, service, &key)? {
            Whose::Of(service) => service,
            Whose::Another => return super::address::run(screen, place, Some(key)),
            Whose::Nobody => return Ok(Done::Back),
        };
        if let Some(one) = super::row_of(service).filter(|one| told != Some(one.id)) {
            told = Some(one.id);
            super::note(screen, one)?;
        }
        if !agreed && key_of(&here(place, service.address)).is_some() {
            let rows = [("Put this one in its place", ""), ("Keep the one that is here", "")];
            if one_of(screen, &format!("{} has a key here already.", service.name), &rows)? != Some(0) {
                return Ok(Done::Back);
            }
            agreed = true;
        }
        match check(screen, place, service, &key, &format!("{} checks the key", service.name))? {
            Some(Ok(models)) => return take(screen, place, service, store, &key, Some(models)),
            Some(Err(why)) => screen.say(&format!("{} {why}. {NOT_KEPT}", service.name), Paint::bad)?,
            None => return bad(screen, &format!("The check was left. {NOT_KEPT}")),
        };
    }
}

/// Ask a service about a key. Esc leaves at once, and then nobody waits for the answer.
pub(super) fn check<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, service: &'static Service, key: &str, status: &str) -> io::Result<Option<Result<Models, KeyTrouble>>> {
    let (here, key) = (Arc::clone(&place.here), key.to_string());
    wait_or_leave(screen, status, move || here.check(service.address, &key))
}

/// Who gets to see a key.
enum Whose {
    Of(&'static Service),
    /// A service that the list does not have.
    Another,
    /// The person left it open.
    Nobody,
}

/// Which service gets to see the key. Only a certain sign or the person decides that.
fn whose<K: Keys, W: Write>(screen: &mut Screen<K, W>, asked: Option<&'static Service>, key: &str) -> io::Result<Whose> {
    match (asked, service_of(key)) {
        (Some(asked), Some(found)) if asked != found => {
            let title = format!("This looks like a key of {}, not of {}.", found.name, asked.name);
            let rows = [(format!("Use it for {}", found.name), ""), (format!("It is for {}", asked.name), "")];
            let rows = rows.each_ref().map(|(name, about)| (name.as_str(), *about));
            Ok(one_of(screen, &title, &rows)?.map_or(Whose::Nobody, |at| Whose::Of(if at == 0 { found } else { asked })))
        }
        (Some(asked), _) => Ok(Whose::Of(asked)),
        (None, Some(found)) => {
            screen.say(&format!("This is a key of {}.", found.name), Paint::dim)?;
            Ok(Whose::Of(found))
        }
        (None, None) => {
            let rows: Vec<(&str, &str)> = SERVICES.iter().map(|service| (service.name, "")).chain([("Another service", "by its address")]).collect();
            Ok(match one_of(screen, "Whose key is it? Only that service gets to see it. Type to find it.", &rows)? {
                Some(at) => SERVICES.get(at).map_or(Whose::Another, |service| Whose::Of(service)),
                None => Whose::Nobody,
            })
        }
    }
}

/// Another model with the key that is here. Its service says which ones there are.
fn more<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, service: &'static Service, source: &LaneKeySource) -> io::Result<Done> {
    let key = match source {
        LaneKeySource::Vault(slot) => place.here.vault(&place.data).get(VAULT_SERVICE, slot).ok().flatten(),
        LaneKeySource::EnvVar(name) => crate::env_or_secret(&place.data, name),
        LaneKeySource::KeyFile(path) => eva_router::read_api_key_file(path, Some(&crate::base::home_dir())).ok().map(|k| k.expose().to_string()),
        LaneKeySource::CredentialsFile(_) | LaneKeySource::InlinePresent => None,
    };
    // The running Eva can read a key of hers that nobody else can.
    let Some(key) = key else {
        list_in_eva(place, service);
        return Ok(Done::Models(words_for(service)));
    };
    match check(screen, place, service, &key, &format!("{} lists its models", service.name))? {
        Some(Ok(models)) => {
            eva_turns::learn_facts(service.address, models);
            list_in_eva(place, service);
        }
        Some(Err(why)) => screen.say(&format!("{} {why}.", service.name), Paint::warn)?,
        None => return Ok(Done::Back),
    }
    Ok(Done::Models(words_for(service)))
}

/// Opens the list with the models of this service.
fn words_for(service: &Service) -> String {
    format!("{}{SHOW}", service.name.to_lowercase())
}

/// Whether Eva can talk to this model of a service.
pub(crate) fn can_answer(address: &str, model: &str) -> bool {
    can_chat(model) && (address != DEEPSEEK.address || matches!(model, "deepseek-flash" | "deepseek-v4-pro"))
}

/// Let the running Eva ask for the models of her accounts at this service, so that her menu has them.
fn list_in_eva(place: &Place, service: &Service) {
    for account in crate::front::accounts::saved(&place.data).iter().filter(|account| account.reach.base_url.trim_end_matches('/') == service.address) {
        refresh_in_eva(place, &account.id);
    }
}

/// Without this the menu only has the first model for now, and lists the others when it is opened.
fn refresh_in_eva(place: &Place, account: &str) {
    #[cfg(feature = "full")]
    if let Some(eva) = on_this_computer_eva(place) {
        let body = serde_json::json!({"action": "refresh", "account": format!("shared:{account}")});
        let _ = crate::chat::commands::eva::call(eva, "POST", "/api/local/model-menu", Some(&body));
    }
    #[cfg(not(feature = "full"))]
    let _ = (place, account);
}

/// Keep a key that its service took, and say what comes next. `models` is missing when the service
/// gave the key itself and did not list its models now.
pub(super) fn take<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, service: &'static Service, store: Store, key: &str, models: Option<Models>) -> io::Result<Done> {
    let listed: Option<Vec<&str>> = models.as_ref().map(|models| models.iter().map(|(model, _)| model.as_str()).filter(|model| can_answer(service.address, model)).collect());
    // The one that Eva knows to be a good beginning.
    let good = service.first.iter().find(|first| listed.as_ref().is_none_or(|listed| listed.contains(first)));
    let Some(model) = good.copied().or_else(|| listed.as_ref()?.first().copied()).map(str::to_string) else {
        screen.say(&format!("{} took the key and named no model for it. Look at the rights and the plan of the key. {NOT_KEPT}", service.name), Paint::warn)?;
        return Ok(Done::Stay);
    };
    let good = good.is_some();
    let there = here(place, service.address);
    let kept = wait(screen, "Eva keeps the key…", || if there.is_empty() { keep(place, service, store, key, &model) } else { replace(place, service, &there, store, key) })?;
    if let Err(why) = kept.unwrap_or_else(|| Err(format!("The key could not be kept. {NOT_KEPT}"))) {
        return bad(screen, &why);
    }
    if let Some(models) = models {
        eva_turns::learn_facts(service.address, models);
    }
    screen.say(&format!("{} is ready. {}", service.name, if key.is_empty() { "It needs no key.".into() } else { store.words(place) }), Paint::ok)?;
    if !there.is_empty() {
        list_in_eva(place, service);
        return Ok(Done::Models(words_for(service)));
    }
    next(screen, place, good.then_some(model), words_for(service))
}

/// The same for a service that wants no key.
pub(super) fn keyless<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, service: &'static Service, models: Models) -> io::Result<Done> {
    #[cfg(feature = "full")]
    if on_this_computer_eva(place).is_some() {
        return take(screen, place, service, Store::Eva, "", Some(models));
    }
    take(screen, place, service, Store::System, "", Some(models))
}

/// A good model answers by itself where none did. Otherwise the list comes, and Esc leaves
/// everything as it is.
pub(super) fn next<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, good: Option<String>, all: String) -> io::Result<Done> {
    match (&place.answers, good) {
        (None, Some(good)) => Ok(Done::Models(good)),
        (None, None) => Ok(Done::Models(all)),
        (Some(now), _) => {
            screen.say(&format!("{now} still answers. Take another model from the list, or press Esc."), Paint::dim)?;
            Ok(Done::Models(all))
        }
    }
}

/// Keep the key with a first model.
fn keep(place: &Place, service: &Service, store: Store, key: &str, model: &str) -> Result<(), String> {
    #[cfg(feature = "full")]
    if store == Store::Eva {
        let eva = on_this_computer_eva(place).ok_or("Eva stopped meanwhile. Nothing was kept.")?;
        return keep_in_eva(eva, service, key, model).map(|account| refresh_in_eva(place, &account));
    }
    let config = place.data.join(base::CONFIG_FILE_NAME);
    let name = free_name(&config, &super::id_of(service))?;
    if key.is_empty() {
        return lanes_cmd::add_lane_to_config(&config, &name, service.address, model, AddKeySource::None);
    }
    let (vault, slot) = keep_slot(place, store, &name, key)?;
    lanes_cmd::add_lane_to_config(&config, &name, service.address, model, AddKeySource::Vault(&slot)).inspect_err(|_| drop(vault.delete(VAULT_SERVICE, &slot)))
}

/// Put a key where the old one is. The models that use it stay.
fn replace(place: &Place, service: &Service, there: &[ConfiguredLane], store: Store, key: &str) -> Result<(), String> {
    let accounts = crate::front::accounts::saved(&place.data);
    let mut slots: Vec<&str> = Vec::new();
    for lane in there {
        match lane.key_spec.as_ref().map(|spec| &spec.source) {
            Some(LaneKeySource::Vault(slot)) if !slots.contains(&slot.as_str()) => slots.push(slot),
            Some(LaneKeySource::Vault(_)) | None => {}
            Some(LaneKeySource::EnvVar(name)) => return Err(format!("The key of {} is in the variable {name}. Change it there. {NOT_KEPT}", service.name)),
            Some(LaneKeySource::KeyFile(_)) => return Err(format!("The key of {} is in a key file. Change it there. {NOT_KEPT}", service.name)),
            Some(LaneKeySource::CredentialsFile(_)) => return Err(format!("The service account of {} is in a credentials file. Change it there. {NOT_KEPT}", service.name)),
            Some(LaneKeySource::InlinePresent) => return Err(format!("The key of {} stands in eva.toml itself. Change it there. {NOT_KEPT}", service.name)),
        }
    }
    for slot in slots {
        if let Some(account) = accounts.iter().find(|account| slot.strip_prefix("lane:") == Some(&account.id)) {
            in_eva(place, "PUT", &account.id, "/key", Some(&serde_json::json!({"api_key": key})))?;
            continue;
        }
        let kept = match store {
            Store::File => FileVault::in_dir(&place.data).put(VAULT_SERVICE, slot, key),
            _ => place.here.vault(&place.data).put(VAULT_SERVICE, slot, key),
        };
        kept.map_err(|_| "The key store of this computer did not take the key, so the old one stays. Unlock it and try again.")?;
    }
    Ok(())
}

#[cfg(feature = "full")]
/// The running Eva of this computer. A key does not travel to another one.
pub(super) fn on_this_computer_eva(place: &Place) -> Option<&dyn crate::chat::api::ChatApi> {
    let near = |address: &str| url::Url::parse(address).is_ok_and(|url| url.host_str().is_some_and(eva_endpoints::is_loopback));
    place.eva.as_deref().filter(|eva| near(&eva.base_url()))
}

#[cfg(feature = "full")]
fn keep_in_eva(eva: &dyn crate::chat::api::ChatApi, service: &Service, key: &str, model: &str) -> Result<String, String> {
    use crate::chat::commands::eva::call;
    let known = call(eva, "GET", "/api/local/model-router", None)?;
    let none = |list: &str| known[list].as_array().is_none_or(Vec::is_empty);
    // The first model of a new Eva is the one she begins with. Later nobody changes that by a sign-in.
    let first = none("lanes") && none("shared_providers");
    let names: Vec<String> = ["shared_providers", "api_connections"].iter()
        .flat_map(|list| known[*list].as_array().into_iter().flatten())
        .filter_map(|one| one["label"].as_str().map(str::to_lowercase)).collect();
    let name = (1..).map(|n| if n == 1 { service.name.to_string() } else { format!("{} {n}", service.name) })
        .find(|name| !names.contains(&name.to_lowercase())).unwrap_or_default();
    let mut body = serde_json::json!({
        "label": name, "provider": service.kind, "api_key": key, "model": model,
        "set_default": first, "apply_to_all_agents": false,
    });
    if service.kind.is_empty() {
        body["provider"] = "openai_compat".into();
        body["base_url"] = service.address.into();
        body["keyless"] = key.is_empty().into();
    }
    let kept = call(eva, "POST", "/api/local/model-router/provider", Some(&body))?;
    Ok(kept["id"].as_str().unwrap_or_default().into())
}

/// `openai`, or `openai-2` when there is one already.
pub(crate) fn free_name(config: &Path, word: &str) -> Result<String, String> {
    let taken: Vec<String> = lanes_cmd::read_lanes(config)?.into_iter().map(|lane| lane.name).collect();
    Ok((1..).map(|n| if n == 1 { word.to_string() } else { format!("{word}-{n}") }).find(|name| !taken.contains(name)).unwrap_or_default())
}

/// Put a key into a place of its own. Returns the store and the place in it.
pub(super) fn keep_slot(place: &Place, store: Store, name: &str, key: &str) -> Result<(Box<dyn Vault>, String), String> {
    let vault: Box<dyn Vault> = match store {
        Store::File => Box::new(FileVault::in_dir(&place.data)),
        _ => place.here.vault(&place.data),
    };
    // Another Eva on this computer can have a key under the same name, and keeps it.
    let random = random().ok_or("This computer gave no random numbers. Nothing was kept.")?;
    let slot = format!("lane:{name}:{}", random.chars().take(12).collect::<String>());
    vault.put(VAULT_SERVICE, &slot, key).map_err(|_| match store {
        Store::File => "The file for the key could not be written, so nothing was kept.",
        _ => "The key store of this computer did not take the key, so nothing was kept. Unlock it and try again.",
    })?;
    Ok((vault, slot))
}

/// Take the key of a service away, with its models here.
pub(super) fn take_away<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, service: &Service) -> io::Result<Done> {
    let there = here(place, service.address);
    if there.is_empty() {
        screen.say(&format!("There is no key of {} here.", service.name), Paint::dim)?;
        return Ok(Done::Stay);
    }
    remove(screen, place, service.name, &there)
}

/// Take these models away, and the keys that no other model uses. Says what is still there.
pub(super) fn remove<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, name: &str, there: &[ConfiguredLane]) -> io::Result<Done> {
    let title = format!("Take away the key of {name} and {} here?", match there.len() {
        1 => "its model".to_string(),
        n => format!("its {n} models"),
    });
    if one_of(screen, &title, &[("Take it away", "The key itself stays good at the service"), ("Keep it", "")])? != Some(0) {
        return Ok(Done::Back);
    }
    let config = place.data.join(base::CONFIG_FILE_NAME);
    let in_file: Vec<String> = lanes_cmd::read_lanes(&config).unwrap_or_default().into_iter().map(|lane| lane.name).collect();
    let accounts = crate::front::accounts::saved(&place.data);
    let vault = place.here.vault(&place.data);
    let mut trouble = None;
    let mut variables: Vec<&str> = Vec::new();
    for lane in there {
        let source = lane.key_spec.as_ref().map(|spec| &spec.source);
        let done = if in_file.contains(&lane.id) {
            if let Some(LaneKeySource::EnvVar(name)) = source {
                variables.push(name);
            }
            match lanes_cmd::remove_lane_from_config(&config, &lane.id, vault.as_ref()) {
                Ok((_, None)) => Ok(()),
                Ok((_, Some(_))) => Err(format!("The models of {name} are gone, and the key store of this computer did not give up the key. Unlock it and delete the entry {} there.", match source {
                    Some(LaneKeySource::Vault(slot)) => slot,
                    _ => &lane.id,
                })),
                Err(why) => Err(why),
            }
        } else if accounts.iter().any(|one| one.id == lane.id) {
            // A further model of an account goes with it.
            let further = matches!(source, Some(LaneKeySource::Vault(slot)) if *slot != format!("lane:{}", lane.id));
            if let Some(LaneKeySource::EnvVar(name)) = source {
                variables.push(name);
            }
            if further { Ok(()) } else { in_eva(place, "DELETE", &lane.id, "?models=true", None) }
        } else {
            Ok(())
        };
        trouble = trouble.or(done.err());
    }
    match (trouble, variables.first()) {
        (Some(why), _) => bad(screen, &why),
        (None, Some(variable)) => screen.say(&format!("The models of {name} are gone. The key itself is in the variable {variable}, which Eva does not change."), Paint::warn).map(|()| Done::Stay),
        (None, None) => screen.say(&format!("The key of {name} is gone from this computer."), Paint::dim).map(|()| Done::Stay),
    }
}

/// Change an account that the running Eva keeps.
fn in_eva(place: &Place, method: &str, account: &str, what: &str, body: Option<&serde_json::Value>) -> Result<(), String> {
    #[cfg(feature = "full")]
    if let Some(eva) = on_this_computer_eva(place) {
        let path = format!("/api/local/model-router/provider/{}{what}", crate::chat::api::encode(account));
        return crate::chat::commands::eva::call(eva, method, &path, body).map(drop);
    }
    let _ = (place, method, account, what, body);
    Err("The running Eva keeps this key, and she does not answer now. Start her with eva service start and try again.".into())
}

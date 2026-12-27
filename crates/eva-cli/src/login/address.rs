//! A service that Eva does not know: the person types its address, and the key when it wants one.

use super::{bad, key, one_of, Done, Place};
use crate::chat::commands::eva::wait_or_leave;
use super::here::Here;
use eva_endpoints::{normalise_address, KeyTrouble, ModelFacts};
use eva_plugins::openrouter::is_key;
use eva_plugins::sign_ins::{self, is_plan_token, looks_like_key, Service};
use eva_tui::{Choice, Keys, Paint, Screen};
use std::io::{self, Write};
use std::sync::Arc;

/// Its row and its address, called after the name of its computer. It stays until the program ends,
/// like the ones that Eva knows, and nobody types more than a few.
fn service(address: String) -> &'static Service {
    let host = address.split("://").nth(1).unwrap_or(&address);
    let name = host.split('/').next().unwrap_or(host).to_string();
    Box::leak(Box::new(Service { kind: "", name: name.leak(), address: address.leak(), page: "", begins: &[], first: &[] }))
}

/// The address that lists models, and what it says without a key. A bare name mostly means its `/v1`.
fn look(here: &dyn Here, address: String) -> (String, Result<Vec<(String, ModelFacts)>, KeyTrouble>) {
    let bare = address.split("://").nth(1).is_some_and(|rest| !rest.contains('/'));
    if bare {
        let longer = format!("{address}/v1");
        let said = here.check(&longer, "");
        if !matches!(said, Err(KeyTrouble::Odd(404))) {
            return (longer, said);
        }
    }
    let said = here.check(&address, "");
    (address, said)
}

/// `given` is a key that was pasted before anybody knew whose it is.
pub(super) fn run<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, given: Option<String>) -> io::Result<Done> {
    let address = loop {
        let Choice::Made(typed) = screen.ask_line("Address of the service, as its documentation gives it for programs that speak like OpenAI. For example https://api.example.com/v1", false)? else {
            return Ok(Done::Back);
        };
        if typed.trim().is_empty() {
            return Ok(Done::Back);
        }
        // An address has a slash or a dot, and only the keys of Google have dots as well.
        let address = typed.contains('/') || typed.contains('.') && !typed.contains('_') && !typed.trim().starts_with("AQ.");
        if looks_like_key(&typed) && !address {
            screen.say("That looks like a key. The address comes first, and Eva asks for the key hidden.", Paint::bad)?;
            continue;
        }
        if let Some(no) = sign_ins::closed(&typed) {
            return super::begin(screen, place, no, false);
        }
        match normalise_address(&typed) {
            Ok(address) => break address,
            Err(why) => screen.say(&why.to_string(), Paint::bad)?,
        }
    };
    if let Some(known) = sign_ins::service_at(&address) {
        screen.say(&format!("This is the address of {}.", known.name), Paint::dim)?;
        return key::run(screen, place, Some(known), given);
    }
    // Without a key first: that shows whether somebody is there, and whether a key is wanted.
    let here = Arc::clone(&place.here);
    let Some((address, open)) = wait_or_leave(screen, &format!("Asking {}", service(address.clone()).name), move || look(here.as_ref(), address))? else {
        return Ok(Done::Back);
    };
    let service = service(address);
    match open {
        // Its list is open to everybody, and only the person knows whether its answers are too.
        Ok(models) if given.is_none() => match one_of(screen, &format!("{} shows its models without a key.", service.name), &[("It wants a key for answers", ""), ("It needs no key", "")])? {
            Some(0) => {}
            Some(_) => return key::keyless(screen, place, service, models),
            None => return Ok(Done::Back),
        },
        Err(KeyTrouble::Away) => return bad(screen, &format!("{} does not answer. Look at the address and at your connection.", service.name)),
        Err(KeyTrouble::Odd(404)) => return bad(screen, &format!("{} lists no models at this address. Its documentation names the address, often one that ends with /v1.", service.name)),
        _ => {}
    }
    let Some(store) = key::store(screen, place)? else { return Ok(Done::Back) };
    let mut given = given;
    loop {
        let typed = match given.take() {
            Some(key) => key,
            None => match screen.ask_secret(&format!("Paste your key of {}. It stays hidden.", service.name))? {
                Choice::Made(key) => key,
                _ => return Ok(Done::Back),
            },
        };
        if super::looks_like_unambiguous_file_path(&typed) {
            screen.say("That looks like a file path, not an API key. Paste the key itself, or use eva lanes add with --key-file.", Paint::bad)?;
            continue;
        }
        if is_plan_token(&typed) {
            return bad(screen, &key::plan_token(place));
        }
        if !is_key(&typed) {
            screen.say("That is not a key. Copy it again, without spaces.", Paint::bad)?;
            continue;
        }
        match key::check(screen, place, service, &typed, &format!("{} checks the key", service.name))? {
            Some(Ok(models)) => return key::take(screen, place, service, store, &typed, Some(models)),
            Some(Err(why)) => screen.say(&format!("{} {why}. Nothing was kept.", service.name), Paint::bad)?,
            None => return bad(screen, "The check was left. Nothing was kept."),
        }
    }
}

/// The services on the internet that are here with a key and that no row of the list names.
pub(super) fn there(place: &Place) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for lane in crate::front::models::lanes(&place.data) {
        let address = lane.reach.base_url.trim_end_matches('/').to_string();
        let own = lane.kind == "openai" && lane.key_spec.is_some() && !eva_harness::is_nearby(&address);
        if own && !address.is_empty() && sign_ins::service_at(&address).is_none() && !found.contains(&address) {
            found.push(address);
        }
    }
    found
}

pub(super) fn out<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place) -> io::Result<Done> {
    let there: Vec<&'static Service> = there(place).into_iter().map(service).collect();
    let rows: Vec<(&str, &str)> = there.iter().map(|one| (one.name, one.address)).collect();
    let taken = match there.len() {
        0 => return screen.say("There is no key here for a service of another address.", Paint::dim).map(|()| Done::Stay),
        1 => Some(0),
        _ => one_of(screen, "Take away the key of", &rows)?,
    };
    match taken {
        Some(at) => key::take_away(screen, place, there[at]),
        None => Ok(Done::Back),
    }
}

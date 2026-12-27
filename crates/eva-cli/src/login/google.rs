//! Google Cloud: the sign-in that gcloud makes and keeps, or a key of Vertex AI. Both give every
//! Gemini model that Eva offers.

#[cfg(feature = "full")]
use super::key::on_this_computer_eva;
use super::key::{self, keep_slot, plan_token, Store};
use super::{bad, install, one_of, program, Done, Place};
use crate::chat::commands::eva::{wait, wait_or_leave};
use crate::base;
use crate::front::models::SHOW;
use crate::lanes_cmd::{self, AddKeySource, GoogleFileKind};
use eva_model_vertex::GEMINI_CHOICES;
use eva_plugins::openrouter::is_key;
use eva_plugins::sign_ins::{is_plan_token, service_of, SignIn, GCLOUD};
use eva_plugins::VAULT_SERVICE;
use eva_tui::{Choice, Keys, Paint, Screen};
use std::io::{self, Write};
use std::sync::Arc;

const KEYS_PAGE: &str = "https://console.cloud.google.com/apis/credentials";

pub(super) fn cloud<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, one: &SignIn, code: bool) -> io::Result<Done> {
    let rows = [
        ("API key", "a key or a path to a key file"),
        ("Service account file", "a Google Cloud JSON file"),
        ("Google sign-in (runs out from time to time)", "through gcloud"),
    ];
    match one_of(screen, "Google Cloud (Gemini)", &rows)? {
        Some(0) => key(screen, place),
        Some(1) => service_account(screen, place),
        Some(2) => gcloud_sign_in(screen, place, one, code),
        _ => Ok(Done::Back),
    }
}

fn gcloud_sign_in<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, one: &SignIn, code: bool) -> io::Result<Done> {
    if !install::there(screen, place, one.name, &GCLOUD)? {
        return Ok(Done::Stay);
    }
    let mut begin = true;
    if place.here.google_signed_in() {
        match one_of(screen, "Google Cloud is signed in.", &[("Use it", ""), ("Sign in again", "or with another account"), ("Sign out", "in every program that uses it")])? {
            Some(0) => begin = false,
            Some(1) => {}
            Some(_) => return program::out(screen, place, one, &GCLOUD),
            None => return Ok(Done::Back),
        }
    }
    if begin {
        let args = if code || place.here.far() { GCLOUD.far } else { GCLOUD.login };
        screen.say("The Google Cloud CLI signs in by itself now. Eva goes on when it is done, and Ctrl+C stops it.", Paint::dim)?;
        let mut worked = false;
        if !screen.lend(&mut || worked = place.here.run(&GCLOUD, args))? {
            screen.say(&format!("Run this in a shell: gcloud {}", args.join(" ")), Paint::dim)?;
            return Ok(Done::Stay);
        }
        if !worked || !place.here.google_signed_in() {
            return bad(screen, &format!("Google Cloud is not signed in. What gcloud printed says why. {} begins again.", place.command("login google-cloud")));
        }
        crate::front::models::clear_google_signin_expired(&place.data);
        screen.say("Google Cloud is signed in.", Paint::ok)?;
    }
    let project = match place.here.project() {
        Some(project) => project,
        None => {
            let usual = wait(screen, "Asking gcloud for your project…", || place.here.usual_project())?.flatten();
            const WHICH: &str = "Which Google Cloud project pays for the models?";
            let of_gcloud = match &usual {
                Some(usual) => match one_of(screen, WHICH, &[(usual, "the one of gcloud"), ("Another one", "type its ID")])? {
                    Some(0) => true,
                    Some(_) => false,
                    None => return Ok(Done::Stay),
                },
                None => false,
            };
            let project = match usual.filter(|_| of_gcloud) {
                Some(usual) => usual,
                None => match screen.ask_line(&format!("{WHICH} Type its ID:"), false)? {
                    Choice::Made(typed) if !typed.trim().is_empty() => typed.trim().to_string(),
                    _ => return Ok(Done::Stay),
                },
            };
            if let Err(why) = place.here.set_project(&project) {
                return bad(screen, &why);
            }
            project
        }
    };
    #[cfg(feature = "full")]
    if let Some(eva) = on_this_computer_eva(place) {
        // Her chats use a Google model only when it was saved, and she asks Google for it first.
        let model = GEMINI_CHOICES[0];
        let body = serde_json::json!({"action": "save", "target": {"project": project, "location": "global", "model": model, "effort": ""}});
        let saved = wait(screen, "Google checks the sign-in…", || crate::chat::commands::eva::call(eva, "POST", "/api/agents/vertex", Some(&body)))?;
        return match saved {
            Some(Ok(_)) => key::next(screen, place, Some(model.into()), all()),
            Some(Err(why)) => bad(screen, &why),
            None => bad(screen, "Google did not answer. Try it again."),
        };
    }
    let _ = project;
    key::next(screen, place, Some(GEMINI_CHOICES[0].into()), all())
}

/// Opens the list with the models of Google Cloud.
fn all() -> String {
    format!("vertex ai{SHOW}")
}

/// One key for every Gemini model of Vertex AI: either a path to a one-line key file or a pasted key.
pub(super) fn key<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place) -> io::Result<Done> {
    let there = keyed(place);
    if !there.is_empty() {
        let rows = [("Choose one of its models", ""), ("Put in another key", "it stands beside this one"), ("Take it away", "with its models here")];
        match one_of(screen, "Vertex AI has a key here.", &rows)? {
            Some(0) => return Ok(Done::Models(all())),
            Some(1) => {}
            Some(_) => return key::remove(screen, place, "Vertex AI", &there),
            None => return Ok(Done::Back),
        }
    }
    let mut chosen_store: Option<Store> = None;
    loop {
        let Choice::Made(raw) = screen.ask_secret(&format!("Paste your key of Vertex AI, or a path to a one-line key file. Input stays hidden. Keys: {KEYS_PAGE}"))? else { return Ok(Done::Back) };
        let model = GEMINI_CHOICES[0];
        if super::looks_like_file_path(&raw) {
            if let Some(done) = apply_file(screen, place, GoogleFileKind::ApiKey, &raw)? {
                return Ok(done);
            }
            continue;
        }
        let key = raw;
        if is_plan_token(&key) {
            return bad(screen, &plan_token(place));
        }
        if let Some(other) = service_of(&key) {
            screen.say(&format!("That is a key of {}, not of Vertex AI. Nothing was sent.", other.name), Paint::bad)?;
            continue;
        }
        if !is_key(&key) {
            screen.say("That is not a key. Copy it again, without spaces.", Paint::bad)?;
            continue;
        }
        let store = match chosen_store {
            Some(s) => s,
            None => match key::store(screen, place)? {
                Some(s) => *chosen_store.insert(s),
                None => return Ok(Done::Back),
            },
        };
        #[cfg(feature = "full")]
        let kept = match on_this_computer_eva(place) {
            Some(eva) => wait(screen, "Google checks the key…", || {
                let body = serde_json::json!({"action": "save_key", "key": key, "model": model, "effort": ""});
                crate::chat::commands::eva::call(eva, "POST", "/api/agents/vertex", Some(&body)).map(drop)
            })?,
            None => check(screen, place, &key, model)?.map(|checked| checked.and_then(|()| keep(place, store, &key, model))),
        };
        #[cfg(not(feature = "full"))]
        let kept = check(screen, place, &key, model)?.map(|checked| checked.and_then(|()| keep(place, store, &key, model)));
        match kept {
            Some(Ok(())) => {
                crate::front::models::clear_google_signin_expired(&place.data);
                screen.say(&format!("Vertex AI is ready. {}", store.words(place)), Paint::ok)?;
                return key::next(screen, place, Some(model.into()), all());
            }
            Some(Err(why)) => screen.say(&format!("{} Nothing was kept.", why.trim_end()), Paint::bad)?,
            None => return bad(screen, "The check was left. Nothing was kept."),
        }
    }
}

/// Connect Vertex AI with a Google Cloud service account JSON file (`"type": "service_account"`).
pub(super) fn service_account<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place) -> io::Result<Done> {
    if place.here.find(GCLOUD.command).is_none() {
        screen.say(eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT, Paint::warn)?;
        return Ok(Done::Back);
    }
    loop {
        let Choice::Made(raw) = screen.ask_secret("Path to the Google service account JSON file: (input stays hidden)")? else {
            return Ok(Done::Back);
        };
        if let Some(done) = apply_file(screen, place, GoogleFileKind::ServiceAccount, &raw)? {
            return Ok(done);
        }
    }
}

/// Validate, warn, check, and persist a Vertex key file or service account JSON file.
fn apply_file<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, kind: GoogleFileKind, raw: &str) -> io::Result<Option<Done>> {
    let file = match lanes_cmd::prepare_google_file(kind, raw, &base::home_dir()) {
        Ok(file) => file,
        Err(why) => {
            screen.say(&why, Paint::bad)?;
            return Ok(None);
        }
    };
    if let Some(warn) = file.open_warning() {
        screen.say(&warn, Paint::warn)?;
    }
    let project = match kind {
        GoogleFileKind::ApiKey => String::new(),
        GoogleFileKind::ServiceAccount if !file.project_id.is_empty() => file.project_id.clone(),
        GoogleFileKind::ServiceAccount => match place.here.project() {
            Some(p) => p,
            None => match screen.ask_line("Which Google Cloud project pays for the models? Type its ID:", false)? {
                Choice::Made(typed) if !typed.trim().is_empty() => typed.trim().to_string(),
                _ => return Ok(Some(Done::Back)),
            },
        },
    };
    let model = GEMINI_CHOICES[0];
    #[cfg(feature = "full")]
    let via_eva = match on_this_computer_eva(place) {
        Some(eva) => {
            let (label, body) = match kind {
                GoogleFileKind::ApiKey => ("Google checks the key…", serde_json::json!({"action": "save_key_file", "path": file.stored, "model": model, "effort": ""})),
                GoogleFileKind::ServiceAccount => ("Checking the service account…", serde_json::json!({"action": "save_credentials_file", "path": file.stored, "project": project, "location": "global", "model": model, "effort": ""})),
            };
            Some(wait(screen, label, || crate::chat::commands::eva::call(eva, "POST", "/api/agents/vertex", Some(&body)).map(drop))?)
        }
        None => None,
    };
    #[cfg(not(feature = "full"))]
    let via_eva: Option<Option<Result<(), String>>> = None;
    let kept = match via_eva {
        Some(kept) => kept,
        None => {
            let checked = match kind {
                GoogleFileKind::ApiKey => check(screen, place, file.secret.as_deref().unwrap_or(""), model)?,
                GoogleFileKind::ServiceAccount => {
                    let (here, path) = (Arc::clone(&place.here), file.expanded.clone());
                    wait_or_leave(screen, "Checking the service account", move || here.check_service_account(&path))?
                }
            };
            checked.map(|res| res.and_then(|()| lanes_cmd::save_vertex_file_lane(&place.data, kind, &file, &project, model).map(drop)))
        }
    };
    match kept {
        Some(Ok(())) => {
            crate::front::models::clear_google_signin_expired(&place.data);
            screen.say("Vertex AI is ready. Eva kept only the file path in eva.toml.", Paint::ok)?;
            Ok(Some(key::next(screen, place, Some(model.into()), all())?))
        }
        Some(Err(why)) => {
            let why = lanes_cmd::redact_file_path(why, &file.stored, &file.expanded);
            screen.say(&format!("{} Nothing was kept.", why.trim_end()), Paint::bad)?;
            Ok(None)
        }
        None => Ok(Some(bad(screen, "The check was left. Nothing was kept.")?)),
    }
}

/// The models here that a Vertex AI API key answers for.
pub(super) fn keyed(place: &Place) -> Vec<crate::ConfiguredLane> {
    crate::front::models::lanes(&place.data).into_iter().filter(|lane| lane.kind == "vertex" && crate::lane_uses_api_key(lane)).collect()
}

fn check<K: Keys, W: Write>(screen: &mut Screen<K, W>, place: &Place, key: &str, model: &'static str) -> io::Result<Option<Result<(), String>>> {
    let (here, key) = (Arc::clone(&place.here), key.to_string());
    wait_or_leave(screen, "Google checks the key", move || here.check_vertex(&key, model))
}

fn keep(place: &Place, store: Store, key: &str, model: &str) -> Result<(), String> {
    let config = place.data.join(base::CONFIG_FILE_NAME);
    let name = super::key::free_name(&config, "gemini")?;
    let (vault, slot) = keep_slot(place, store, &name, key)?;
    lanes_cmd::add_vertex_lane_to_config(&config, &name, model, "", AddKeySource::Vault(&slot)).inspect_err(|_| drop(vault.delete(VAULT_SERVICE, &slot)))
}

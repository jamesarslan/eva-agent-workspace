#[path = "../../../eva-signin-openai/tests/provider/mod.rs"]
mod provider;

use super::*;
use eva_turns::plan::sign_in::{Accounts, Folder};
use provider::{browser, FakeClock, Provider, NO_PLAN_SCOPE};
use std::sync::{Arc, Mutex};

struct Place {
    dir: tempfile::TempDir,
    provider: Provider,
    accounts: Arc<Accounts>,
}

fn place() -> Place {
    let dir = tempfile::tempdir().unwrap();
    let provider = Provider::start(FakeClock::new(1_800_000_000));
    provider.cfg(|state| state.models = json!({"models": [{"slug": "gpt-demo", "display_name": "GPT Demo", "visibility": "list"}]}));
    let accounts = provider.accounts(Folder::new(dir.path().join(plan::sign_in::FOLDER)));
    plan::use_accounts(dir.path(), Arc::clone(&accounts));
    Place { dir, provider, accounts }
}

/// What a command says, in place of the terminal.
fn said(work: impl FnOnce(&mut dyn Write) -> Result<(), Failed>) -> Result<String, String> {
    let mut out = Vec::new();
    match work(&mut out) {
        Ok(()) => Ok(String::from_utf8(out).unwrap()),
        Err(Failed::Said(why)) => Err(why),
        Err(Failed::Out(error)) => panic!("{error}"),
    }
}

impl Place {
    /// Signs in with a browser that says yes at once, or that the person opens from the address.
    fn sign_in(&self, account: Option<&str>, turn_on: bool, client: &'static str) -> Result<String, String> {
        let person = Mutex::new(None);
        let open = |address: &str| {
            let address = address.to_string();
            *person.lock().unwrap() = Some(std::thread::spawn(move || browser(&address, client)));
            true
        };
        said(|out| sign_in(self.dir.path(), account, turn_on, &open, out))
    }
}

#[test]
fn signing_in_shows_the_page_and_says_once_that_the_plan_is_used() {
    let place = place();
    let dir = place.dir.path();
    assert!(said(|out| list(dir, false, out)).unwrap().contains("eva chatgpt sign-in"));
    let first = place.sign_in(None, false, "oaiapp_cli").unwrap();
    assert!(first.contains("person@example.com. Using ChatGPT plan.") && first.contains(WELCOME) && first.contains(MANAGE_USAGE), "{first}");
    let again = place.sign_in(Some("Person@example.com"), false, "oaiapp_cli").unwrap();
    assert!(again.contains("Using ChatGPT plan") && !again.contains(WELCOME), "{again}");

    let all = said(|out| list(dir, false, out)).unwrap();
    assert!(all.contains("person@example.com  ready"), "{all}");
    let models = said(|out| models(dir, None, false, out)).unwrap();
    assert!(models.contains("gpt-demo  GPT Demo"), "{models}");
    for text in [first, again, all, said(|out| list(dir, true, out)).unwrap()] {
        assert!(!text.contains("acc-secret") && !text.contains("ref-secret"), "{text}");
    }
}

#[test]
fn a_no_to_the_plan_is_said_and_can_be_changed() {
    let place = place();
    place.provider.cfg(|state| state.scope = NO_PLAN_SCOPE.into());
    let said = place.sign_in(None, false, "oaiapp_no").unwrap();
    assert!(said.contains("may not use the plan") && said.contains("--turn-on"), "{said}");
    assert!(plan::ready(place.dir.path()).is_empty());
    place.provider.cfg(|state| state.scope = provider::FULL_SCOPE.into());
    assert!(place.sign_in(Some("person@example.com"), true, "oaiapp_no").unwrap().contains(WELCOME));
}

#[test]
fn signing_out_ends_the_sign_in_and_remove_forgets_the_account() {
    let place = place();
    let dir = place.dir.path();
    place.sign_in(None, false, "oaiapp_out").unwrap();
    assert!(said(|out| sign_out(dir, "nobody", false, false, out)).unwrap_err().contains("no ChatGPT account called \"nobody\""));
    assert!(said(|out| sign_out(dir, "person@example.com", false, false, out)).unwrap().contains("no longer valid at OpenAI"));
    assert!(said(|out| list(dir, false, out)).unwrap().contains("signed out"));
    assert!(said(|out| models(dir, None, false, out)).unwrap_err().contains("not signed in"));
    said(|out| sign_out(dir, "person@example.com", true, false, out)).unwrap();
    assert!(place.accounts.list().unwrap().is_empty());
    place.sign_in(None, false, "oaiapp_out").unwrap();
    sign_out_of_all(dir);
    assert!(place.accounts.list().unwrap().iter().all(|account| !account.signed_in));
}

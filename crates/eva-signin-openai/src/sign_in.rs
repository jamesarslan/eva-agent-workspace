//! One sign-in: the address for the browser, the way back to this computer, and the check of who it
//! was. The saved account stays as it is until all of that is right.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use url::Url;

use crate::accounts::{code, id_of, scopes, status, tokens, Account, Accounts, Record};
use crate::browser::{Door, Page};
use crate::id_token::{checked, Wanted};
use crate::{encoded, random, sha256, Trouble, NAME, PLAN, SCOPES};

/// Stands in the first request of a person, in place of the client ID that they do not have yet.
const NEW: &str = "dynamic_agent_client";

/// A sign-in that waits for the person in the browser.
pub struct Waiting {
    accounts: Arc<Accounts>,
    door: Door,
    address: String,
    back: String,
    state: String,
    nonce: String,
    verifier: String,
    /// The account that signs in again.
    known: Option<(String, Record)>,
}

/// A finished sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub account: Account,
    /// Eva uses the plan of this account for the first time, so she says so once.
    pub first: bool,
}

impl Accounts {
    /// Begins a sign-in: a new account, or a saved one. `turn_on` asks once more for the use of the
    /// plan, when the person said no before and now wants it.
    pub fn begin(self: &Arc<Self>, id: Option<&str>, turn_on: bool) -> Result<Waiting, Trouble> {
        let known = id.map(|id| Ok((id.to_string(), self.current(id)?))).transpose()?;
        let host = self.host()?;
        let door = Door::open()?;
        let back = format!("http://127.0.0.1:{}{}", door.port(), crate::browser::BACK);
        let (state, nonce, verifier) = (random()?, random()?, random()?);
        let challenge = encoded(sha256(&verifier).as_ref());
        let client = known.as_ref().map_or(NEW, |(_, record)| record.client_id.as_str());
        let mut ask = vec![
            ("client_id", client), ("ext_agent_host_id", &host), ("response_type", "code"), ("redirect_uri", &back), ("scope", SCOPES),
            ("resource", self.place.api()), ("state", &state), ("nonce", &nonce), ("code_challenge_method", "S256"), ("code_challenge", &challenge),
        ];
        if known.is_none() {
            ask.push(("agent_name_hint", NAME));
        } else if turn_on {
            ask.push(("prompt", "consent"));
        }
        let address = Url::parse_with_params(&self.place.authorize, ask).map_err(|error| Trouble::Computer(error.to_string()))?.into();
        Ok(Waiting { accounts: Arc::clone(self), door, address, back, state, nonce, verifier, known })
    }
}

impl Waiting {
    /// The page for the person's browser. It holds no token.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// The port of this computer that the browser comes back to.
    pub fn port(&self) -> u16 {
        self.door.port()
    }

    /// Waits for the person, checks who it was and saves the account.
    pub fn finish(self, longest: Duration, stop: &AtomicBool) -> Result<Signed, Trouble> {
        let mut page = self.door.wait(&self.state, longest, stop)?;
        let signed = self.signed(&page);
        page.answer(signed.as_ref().map(|_| ()));
        signed
    }

    fn signed(&self, page: &Page) -> Result<Signed, Trouble> {
        let place = &self.accounts.place;
        if page.get("iss").is_some_and(|issuer| issuer != place.issuer) {
            return Err(Trouble::NotProven("the answer in the browser does not come from OpenAI"));
        }
        match page.get("error") {
            Some("access_denied") => return Err(Trouble::Declined),
            Some(_) => return Err(Trouble::NotProven("OpenAI ended it in the browser")),
            None => {}
        }
        let client = match (&self.known, page.get("client_id")) {
            (Some((_, record)), given) if given.is_none_or(|given| given == record.client_id) => record.client_id.clone(),
            (Some(_), _) => return Err(Trouble::AnotherAccount),
            (None, Some(given)) if !given.is_empty() && given != NEW => given.to_string(),
            (None, _) => return Err(Trouble::NotProven("OpenAI did not finish Eva's registration")),
        };
        let code_given = page.get("code").ok_or(Trouble::NotProven("the browser brought no answer"))?;
        let said = self.accounts.wire.post(&place.token, &[
            ("grant_type", "authorization_code"), ("client_id", &client), ("code", code_given), ("code_verifier", &self.verifier),
            ("redirect_uri", &self.back), ("resource", place.api()),
        ])?;
        if said.status != 200 {
            return Err(match code(&said) {
                "invalid_grant" => Trouble::NotProven("OpenAI did not take the answer of the browser"),
                "invalid_client" => Trouble::Registration,
                _ => status(&said),
            });
        }
        let incomplete = || Trouble::NotProven("OpenAI's answer was not complete");
        let now = self.accounts.clock.now();
        let new = tokens(&said.body, now, None).ok_or_else(incomplete)?;
        let granted = scopes(&said.body).ok_or_else(incomplete)?;
        let keys = self.accounts.wire.get(&place.keys, None)?;
        let wanted = Wanted { issuer: &place.issuer, client: &client, nonce: &self.nonce, now };
        let person = checked(said.body["id_token"].as_str().ok_or_else(incomplete)?, &keys.body, &wanted)?;
        if self.known.as_ref().is_some_and(|(_, record)| !record.is(&person)) {
            return Err(Trouble::AnotherAccount);
        }
        let id = id_of(&place.issuer, &client);
        let _held = self.accounts.hold(&id)?;
        // As it is now: somebody may have signed out while the browser was open.
        let before = self.accounts.current(&id).ok();
        if before.as_ref().is_some_and(|record| !record.is(&person)) {
            return Err(Trouble::AnotherAccount);
        }
        let uses_plan = granted.iter().any(|scope| scope == PLAN);
        let used = before.as_ref().is_some_and(|record| record.plan_used);
        let record = Record {
            issuer: place.issuer.clone(),
            client_id: client,
            subject: person.subject,
            email: person.email,
            added: before.as_ref().map_or(now, |record| record.added),
            scopes: granted,
            plan_used: used || uses_plan,
            tokens: Some(new),
        };
        self.accounts.write(&id, &record)?;
        let account = self.accounts.list()?.into_iter().find(|account| account.id == id).ok_or(Trouble::UnknownAccount)?;
        Ok(Signed { account, first: uses_plan && !used })
    }
}

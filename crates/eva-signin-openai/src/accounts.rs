//! The saved accounts: their tokens, renewing them, and signing out.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files::{Files, Folder, Held};
use crate::id_token::Person;
use crate::web::{Clock, Said, SystemClock, Web, Wire};
use crate::{lock, Place, Trouble, PLAN};

/// Renew a token this many seconds before it ends.
const EARLY: u64 = 300;
const HOST: &str = "host";
/// The errors after which a renewal token is worth nothing any more, as OpenAI lists them.
const ENDED: [&str; 6] =
    ["invalid_grant", "invalid_refresh_token", "token_expired", "refresh_token_expired", "refresh_token_invalidated", "refresh_token_reused"];

/// An account as a person sees it. It holds no token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Account {
    /// Eva's own name for it, which stays the same.
    pub id: String,
    /// The e-mail address, with a number when several accounts have the same one.
    pub label: String,
    pub signed_in: bool,
    /// The person allowed Eva to use the plan.
    pub uses_plan: bool,
}

/// How signing out went. The tokens on this computer are gone in both cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignedOut {
    /// OpenAI confirmed it.
    Everywhere,
    /// OpenAI could not be asked.
    HereOnly,
}

impl SignedOut {
    pub fn sentence(self) -> &'static str {
        match self {
            SignedOut::Everywhere => "Signed out of ChatGPT. Eva's token is gone from this computer and no longer valid at OpenAI.",
            SignedOut::HereOnly => "Signed out of ChatGPT on this computer. OpenAI did not confirm that the sign-in has ended there. To be sure, disconnect Eva in ChatGPT's settings.",
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Tokens {
    pub access: String,
    pub renewal: String,
    /// When the access token ends, in seconds since 1970.
    pub ends: u64,
    /// OpenAI renews nothing before this.
    #[serde(default)]
    pub not_before: u64,
}

/// One registration of Eva: a person, a workspace, and the client ID that OpenAI gave out for them.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub issuer: String,
    pub client_id: String,
    pub subject: String,
    pub email: String,
    pub added: u64,
    pub scopes: Vec<String>,
    /// The person was told once that the plan is used.
    pub plan_used: bool,
    /// `None` after signing out.
    pub tokens: Option<Tokens>,
}

/// Nobody finds a token in a log.
impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record").field("signed_in", &self.tokens.is_some()).finish_non_exhaustive()
    }
}

impl Record {
    pub(crate) fn uses_plan(&self) -> bool {
        self.scopes.iter().any(|scope| scope == PLAN)
    }

    pub(crate) fn is(&self, person: &Person) -> bool {
        self.subject == person.subject
    }

    fn usable(&self) -> Result<&Tokens, Trouble> {
        let tokens = self.tokens.as_ref().ok_or(Trouble::SignIn)?;
        if self.uses_plan() { Ok(tokens) } else { Err(Trouble::PlanOff) }
    }
}

/// What a token answer holds, for the first one and for every later one.
pub(crate) fn tokens(body: &Value, now: u64, before: Option<&Tokens>) -> Option<Tokens> {
    let text = |name: &str| body[name].as_str().filter(|text| !text.is_empty()).map(str::to_string);
    Some(Tokens {
        access: text("access_token")?,
        renewal: text("refresh_token").or_else(|| before.map(|before| before.renewal.clone()))?,
        ends: now + body["expires_in"].as_u64().unwrap_or(3600),
        not_before: body["earliest_refresh_at"].as_u64().unwrap_or_default(),
    })
}

pub(crate) fn scopes(body: &Value) -> Option<Vec<String>> {
    Some(body["scope"].as_str()?.split_whitespace().map(str::to_string).collect())
}

/// All sign-ins of this Eva.
pub struct Accounts {
    pub(crate) place: Place,
    pub(crate) wire: Box<dyn Wire>,
    pub(crate) clock: Box<dyn Clock>,
    files: Box<dyn Files>,
    /// Renewed tokens that the disk did not take, with the renewal token that it still has.
    unsaved: Mutex<BTreeMap<String, (String, Record)>>,
}

impl Accounts {
    /// The sign-ins in `folder`, with the real network and clock.
    pub fn new(folder: impl Into<std::path::PathBuf>, place: Place) -> Arc<Self> {
        Self::with(place, Box::<Web>::default(), Box::new(SystemClock), Box::new(Folder::new(folder)))
    }

    pub fn with(place: Place, wire: Box<dyn Wire>, clock: Box<dyn Clock>, files: Box<dyn Files>) -> Arc<Self> {
        Arc::new(Self { place, wire, clock, files, unsaved: Mutex::default() })
    }

    pub fn place(&self) -> &Place {
        &self.place
    }

    /// Every account, the oldest first, also those that are signed out.
    pub fn list(&self) -> Result<Vec<Account>, Trouble> {
        let mut found = Vec::new();
        for name in self.files.names().map_err(disk)? {
            let Some(id) = name.strip_suffix(".json").filter(|id| is_id(id)) else { continue };
            // A file that cannot be read does not hide the other accounts.
            if let Ok(record) = self.read(id) {
                found.push((id.to_string(), record));
            }
        }
        found.sort_by(|a, b| (a.1.added, &a.0).cmp(&(b.1.added, &b.0)));
        let mut seen = BTreeMap::<String, usize>::new();
        Ok(found.into_iter().map(|(id, record)| {
            let name = if record.email.is_empty() { "ChatGPT".to_string() } else { record.email.clone() };
            let count = seen.entry(name.clone()).or_default();
            *count += 1;
            let label = if *count == 1 { name } else { format!("{name} ({count})") };
            Account { id, label, signed_in: record.tokens.is_some(), uses_plan: record.uses_plan() }
        }).collect())
    }

    /// A token that is valid now, renewed when it has to be. `refused` is one that OpenAI just did
    /// not take. Nothing is lost by asking: only OpenAI's own word ends a sign-in.
    pub fn token(&self, id: &str, refused: Option<&str>) -> Result<String, Trouble> {
        let good = |record: &Record| -> Result<Option<String>, Trouble> {
            let tokens = record.usable()?;
            let now = self.clock.now();
            let early = now + EARLY >= tokens.ends && now >= tokens.not_before;
            Ok((refused != Some(tokens.access.as_str()) && !early && now < tokens.ends).then(|| tokens.access.clone()))
        };
        if let Some(token) = good(&self.current(id)?)? {
            return Ok(token);
        }
        let _held = self.hold(id)?;
        // Another program of Eva may have renewed it meanwhile, or signed out.
        let record = self.current(id)?;
        if let Some(token) = good(&record)? {
            return Ok(token);
        }
        let old = record.usable()?.clone();
        match self.renew(id, record) {
            // It still counts for a few minutes.
            Err(trouble) if trouble.passes() && refused.is_none() && self.clock.now() < old.ends => Ok(old.access),
            renewed => renewed,
        }
    }

    /// Only while the account is held.
    fn renew(&self, id: &str, mut record: Record) -> Result<String, Trouble> {
        let old = record.usable()?.clone();
        let form = [
            ("grant_type", "refresh_token"), ("client_id", &record.client_id), ("refresh_token", &old.renewal), ("resource", self.place.api()),
        ];
        let said = self.wire.post(&self.place.token, &form)?;
        if said.status != 200 {
            let error = code(&said);
            if ENDED.contains(&error) {
                record.tokens = None;
                lock(&self.unsaved).remove(id);
                self.write(id, &record)?;
                return Err(Trouble::SignIn);
            }
            return Err(if error == "invalid_client" { Trouble::Registration } else { status(&said) });
        }
        // The old renewal token is spent from here on, so the new one must not get lost.
        let new = tokens(&said.body, self.clock.now(), Some(&old)).ok_or(Trouble::Away)?;
        let token = new.access.clone();
        record.tokens = Some(new);
        if let Some(scopes) = scopes(&said.body) {
            record.scopes = scopes;
        }
        if self.write(id, &record).is_err() {
            // The disk may still have an older one than the one that was just spent.
            let mut unsaved = lock(&self.unsaved);
            let on_disk = unsaved.remove(id).map_or(old.renewal, |(from, _)| from);
            unsaved.insert(id.into(), (on_disk, record.clone()));
        } else {
            lock(&self.unsaved).remove(id);
        }
        record.usable()?;
        Ok(token)
    }

    /// Ends the sign-in at OpenAI and removes its tokens here. Which account it was stays, so that
    /// the next sign-in needs no new registration.
    pub fn sign_out(&self, id: &str) -> Result<SignedOut, Trouble> {
        let _held = self.hold(id)?;
        let mut record = self.current(id)?;
        let Some(tokens) = record.tokens.take() else { return Ok(SignedOut::Everywhere) };
        let done = self.revoke(&record.client_id, &tokens.renewal);
        lock(&self.unsaved).remove(id);
        self.write(id, &record)?;
        Ok(if done { SignedOut::Everywhere } else { SignedOut::HereOnly })
    }

    fn revoke(&self, client: &str, renewal: &str) -> bool {
        let form = [("token", renewal), ("token_type_hint", "refresh_token"), ("client_id", client)];
        for pause in [1, 2, 0] {
            let asked = self.revocation().and_then(|address| self.wire.post(&address, &form));
            match asked {
                Ok(said) if said.status == 200 => return true,
                Ok(said) if said.status < 500 => return false,
                _ if pause > 0 => self.clock.sleep(Duration::from_secs(pause)),
                _ => {}
            }
        }
        false
    }

    /// OpenAI says where a sign-in ends. Only an address of its own sign-in service counts.
    fn revocation(&self) -> Result<String, Trouble> {
        let said = self.wire.get(&self.place.about, None)?;
        let own = format!("{}/", self.place.issuer);
        said.body["revocation_endpoint"].as_str().filter(|address| address.starts_with(&own)).map(str::to_string).ok_or(Trouble::Away)
    }

    /// Signs out and forgets the account.
    pub fn remove(&self, id: &str) -> Result<SignedOut, Trouble> {
        let out = self.sign_out(id)?;
        let _held = self.hold(id)?;
        self.files.remove(&format!("{id}.json")).map_err(disk)?;
        Ok(out)
    }

    /// The name of this computer at OpenAI: made once, and it says nothing about the person.
    pub(crate) fn host(&self) -> Result<String, Trouble> {
        let _held = self.files.hold(HOST).map_err(disk)?;
        if let Some(host) = self.files.read(HOST).map_err(disk)? {
            let host = host.trim();
            if host.starts_with("urn:uuid:") {
                return Ok(host.into());
            }
        }
        let host = format!("urn:uuid:{}", uuid(crate::random_bytes()?));
        self.files.write(HOST, &host).map_err(disk)?;
        Ok(host)
    }

    pub(crate) fn hold(&self, id: &str) -> Result<Box<dyn Held>, Trouble> {
        if !is_id(id) {
            return Err(Trouble::UnknownAccount);
        }
        self.files.hold(id).map_err(disk)
    }

    pub(crate) fn write(&self, id: &str, record: &Record) -> Result<(), Trouble> {
        let text = serde_json::to_string_pretty(record).map_err(|error| Trouble::Computer(error.to_string()))?;
        self.files.write(&format!("{id}.json"), &text).map_err(disk)
    }

    /// The account as it is on the disk, or newer when the disk did not take the last change. One
    /// that somebody else changed since counts as the disk has it.
    pub(crate) fn current(&self, id: &str) -> Result<Record, Trouble> {
        let record = self.read(id)?;
        let mut unsaved = lock(&self.unsaved);
        let Some((from, newer)) = unsaved.get(id) else { return Ok(record) };
        if record.tokens.as_ref().is_some_and(|tokens| tokens.renewal == *from) {
            let newer = newer.clone();
            if self.write(id, &newer).is_ok() {
                unsaved.remove(id);
            }
            return Ok(newer);
        }
        unsaved.remove(id);
        Ok(record)
    }

    fn read(&self, id: &str) -> Result<Record, Trouble> {
        if !is_id(id) {
            return Err(Trouble::UnknownAccount);
        }
        let text = self.files.read(&format!("{id}.json")).map_err(disk)?.ok_or(Trouble::UnknownAccount)?;
        let record: Record = serde_json::from_str(&text)
            .map_err(|_| Trouble::Computer("The file of this ChatGPT sign-in is damaged. Sign in again as a new account.".into()))?;
        // The token of another place never goes to this one.
        if record.issuer == self.place.issuer { Ok(record) } else { Err(Trouble::UnknownAccount) }
    }
}

/// Whether the account `id` in `folder` is signed in and may use the plan. It asks nobody.
pub fn ready(folder: &std::path::Path, id: &str) -> bool {
    let text = is_id(id).then(|| std::fs::read_to_string(folder.join(format!("{id}.json"))).ok()).flatten();
    text.and_then(|text| serde_json::from_str::<Record>(&text).ok()).is_some_and(|record| record.usable().is_ok())
}

/// Eva's own name for a registration.
pub(crate) fn id_of(issuer: &str, client: &str) -> String {
    crate::sha256(&format!("{issuer} {client}")).as_ref()[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}

fn is_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn uuid(mut bytes: [u8; 16]) -> String {
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

/// The name of an error, which stands in one of two forms.
pub(crate) fn code(said: &Said) -> &str {
    let error = &said.body["error"];
    error.as_str().or(error["code"].as_str()).or(said.body["code"].as_str()).unwrap_or_default()
}

pub(crate) fn status(said: &Said) -> Trouble {
    if said.status >= 500 { Trouble::Away } else { Trouble::Refused(said.status) }
}

fn disk(error: std::io::Error) -> Trouble {
    Trouble::Computer(format!("Eva could not use the private file of the ChatGPT sign-in: {error}."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_of_a_computer_is_a_random_uuid_of_version_4() {
        assert_eq!(uuid([0xff; 16]), "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(uuid([0; 16]), "00000000-0000-4000-8000-000000000000");
    }

    #[test]
    fn a_name_of_an_account_never_leaves_the_folder() {
        assert!(is_id(&id_of("a", "b")));
        for name in ["", "..", "../../secrets", "host", "0123456789ag", "0123456789abc"] {
            assert!(!is_id(name), "{name}");
        }
    }
}

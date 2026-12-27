//! Signing in to ChatGPT. Codex does it with its own login and keeps what comes of it. Eva only
//! shows the address, and the code when there is one, and hears whether it worked.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use eva_harness::HarnessError;
use serde_json::{json, Value};

use crate::failure;
use crate::pool::Servers;
use crate::program::{SignIn, Starter};
use crate::server::{Event, Server, Trouble, NO_CONVERSATION};

/// How the person confirms the sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The browser of this computer brings the answer back to Codex by itself.
    Browser,
    /// A code that is typed on a page of OpenAI, on any device.
    Code,
}

/// What the person opens, and the code to type there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub url: String,
    pub code: Option<String>,
}

/// A sign-in in progress. Codex forgets it when this is dropped.
pub struct Login {
    server: Server,
    id: String,
    events: Receiver<Event>,
    page: Page,
}

impl Login {
    fn begin_with(starter: &dyn Starter, sign_in: &SignIn, how: How) -> Result<Self, HarnessError> {
        let server = Server::start(starter, sign_in).map_err(|e| failure::no_program(&e))?;
        // The answer may come before anybody could begin to listen for it.
        let events = server.listen(NO_CONVERSATION);
        let kind = if how == How::Code { "chatgptDeviceCode" } else { "chatgpt" };
        let begun = server.call("account/login/start", json!({"type": kind})).map_err(not_begun)?;
        let id = begun["loginId"].as_str().filter(|id| (1..=256).contains(&id.len()));
        let Some(id) = id.map(str::to_string) else { return Err(strange()) };
        // From here on, leaving means that Codex is told.
        let mut login = Self { server, id, events, page: Page { url: String::new(), code: None } };
        login.page = page(&begun, how).ok_or_else(strange)?;
        Ok(login)
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    /// Wait this long for the end of the sign-in. `None` while it is still open.
    pub fn wait(&self, long: Duration) -> Option<Result<(), HarnessError>> {
        loop {
            return match self.events.recv_timeout(long) {
                Ok(Event::Says { method, params }) if method == "account/login/completed" && params["loginId"] == self.id.as_str() => {
                    Some(if params["success"] == true { Ok(()) } else { Err(refused(&params["error"])) })
                }
                Ok(Event::Asks { id, .. }) => {
                    self.server.refuse(&id);
                    continue;
                }
                Ok(Event::Says { .. }) => continue,
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    Some(Err(HarnessError::ModelAccount("Codex ended before the sign-in was done. Try it again.".into())))
                }
            };
        }
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        if !self.server.has_ended() {
            self.server.tell("account/login/cancel", json!({"loginId": self.id}));
        }
    }
}

impl Servers {
    /// Let Codex begin a sign-in. It has a program of its own, so that leaving it leaves nothing.
    pub fn sign_in(&self, sign_in: &SignIn, how: How) -> Result<Login, HarnessError> {
        Login::begin_with(self.starter(), sign_in, how)
    }

    /// Sign out of the ChatGPT account of this sign-in, as `codex logout` does.
    pub fn sign_out(&self, sign_in: &SignIn) -> Result<(), HarnessError> {
        let server = Server::start(self.starter(), sign_in).map_err(|e| failure::no_program(&e))?;
        server.call("account/logout", Value::Null).map_err(failure::of_request)?;
        self.end(sign_in);
        Ok(())
    }
}

fn strange() -> HarnessError {
    HarnessError::ModelAccount("Codex did not begin a sign-in that Eva understands. Update Codex, or run: codex login".into())
}

/// Without internet Codex names an address and the parts of its program. The person needs one sentence.
fn not_begun(trouble: Trouble) -> HarnessError {
    match trouble {
        Trouble::Refused(why) if why.contains("://") || why.contains("sending request") => {
            HarnessError::ModelAccount("The sign-in page of OpenAI could not be reached. Check your connection and try again.".into())
        }
        other => failure::of_request(other),
    }
}

fn refused(error: &Value) -> HarnessError {
    // Codex's words can hold an address with an answer in it. Only a plain sentence is passed on.
    let why = error.as_str().map(str::trim).filter(|why| (1..=200).contains(&why.len()) && !why.contains("://") && !why.contains(['=', '{']) && !why.chars().any(char::is_control));
    HarnessError::ModelAccount(match why {
        Some(why) => format!("The sign-in to ChatGPT did not work. Codex says: {}.", why.trim_end_matches('.')),
        None => "The sign-in to ChatGPT did not work, or it was not allowed there.".into(),
    })
}

/// The page of a sign-in, only when it is really one of OpenAI and holds no answer already.
pub fn page(begun: &Value, how: How) -> Option<Page> {
    let (kind, address) = match how {
        How::Code => ("chatgptDeviceCode", "verificationUrl"),
        How::Browser => ("chatgpt", "authUrl"),
    };
    let raw = begun[address].as_str().filter(|raw| begun["type"] == kind && raw.len() <= 8192)?;
    if raw.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    let theirs = url.scheme() == "https" && matches!(url.host_str(), Some("auth.openai.com" | "chatgpt.com"));
    let bare = url.username().is_empty() && url.password().is_none() && url.port().is_none() && url.fragment().is_none();
    let answers = ["code", "access_token", "id_token", "refresh_token", "client_secret"];
    if !theirs || !bare || url.query_pairs().any(|(name, _)| answers.contains(&name.as_ref())) {
        return None;
    }
    let code = match how {
        How::Browser => None,
        How::Code => Some(begun["userCode"].as_str().filter(|code| is_code(code))?.to_string()),
    };
    Some(Page { url: url.into(), code })
}

/// Whether this can be a code that a person types on a page.
pub fn is_code(code: &str) -> bool {
    (4..=32).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_page_of_openai_without_an_answer_in_it_is_opened() {
        let mut begun = json!({"type": "chatgptDeviceCode", "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD-1234"});
        assert_eq!(page(&begun, How::Code).unwrap().code.as_deref(), Some("ABCD-1234"));
        assert_eq!(page(&begun, How::Browser), None);
        for other in [
            "https://example.com", "http://auth.openai.com", "https://auth.openai.com.example.com", "https://auth.openai.com:1234",
            "https://user@chatgpt.com", "https://auth.openai.com/?access_token=sample", "https://auth.openai.com/#fragment", "https://auth.openai.com/a b",
        ] {
            begun["verificationUrl"] = json!(other);
            assert_eq!(page(&begun, How::Code), None, "{other}");
        }
        begun["verificationUrl"] = json!("https://auth.openai.com/codex/device");
        begun["userCode"] = json!("A B\nCD");
        assert_eq!(page(&begun, How::Code), None);
    }

    #[test]
    fn a_sign_in_without_internet_says_so() {
        let said = |why: &str| not_begun(Trouble::Refused(why.into())).to_string();
        let offline = said("failed to request device code: error sending request for url (https://auth.openai.com/api/accounts/deviceauth/usercode)");
        assert!(offline.contains("Check your connection") && !offline.contains("://"), "{offline}");
        assert!(said("device code login is not enabled").contains("not enabled"));
    }

    #[test]
    fn a_refusal_never_passes_on_an_address() {
        assert!(refused(&json!("Access denied")).to_string().contains("Codex says: Access denied."));
        for bad in [json!("see https://auth.openai.com/x"), json!("code=sample"), Value::Null] {
            let said = refused(&bad).to_string();
            assert!(!said.contains("sample") && !said.contains("://"), "{said}");
        }
    }
}

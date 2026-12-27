//! The other side: what this Eva answers when her owner opens her from another computer of theirs.
//! The request came through SSH and the `eva` command of this computer.
use crate::AppState;
use serde_json::{json, Value};

/// A one-time code and the port to use it on, or why there is none.
pub(crate) fn answer(st: &AppState) -> Value {
    let no = |no: No| json!({"no": no.code(), "address": st.cfg.server.effective_public_url()});
    let bind = st.cfg.server.bind.as_str();
    if crate::normalize_bearer(st.api_bearer.as_deref()).is_none() {
        return no(No::Token);
    }
    // Its web address asks who is there. A page that comes another way may do nothing.
    if !st.cfg.server.cf_access_allowed_emails.is_empty() {
        return no(No::OwnAddress);
    }
    // The connection ends on that computer, at 127.0.0.1.
    let loopback = bind.rsplit_once(':').is_some_and(|(host, _)| matches!(host, "127.0.0.1" | "0.0.0.0" | "[::]" | "localhost"));
    let Some(port) = super::port_of(bind).filter(|_| loopback) else { return no(No::OwnAddress) };
    match st.phone.code_for_visit() {
        Ok(code) => {
            st.db.append_audit("another-eva", "asked_to_open", "");
            json!({"ok": true, "code": code, "port": port})
        }
        Err(_) => no(No::Failed),
    }
}

/// Why the Eva there cannot be opened from here.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum No {
    Token,
    /// It only takes who comes through its web address, which may be known.
    OwnAddress,
    At(String),
    TooOld,
    Failed,
}

impl No {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Token => "no_token",
            Self::OwnAddress | Self::At(_) => "own_address",
            Self::TooOld => "too_old",
            Self::Failed => "failed",
        }
    }

    pub fn text(&self, name: &str) -> String {
        match self {
            Self::Token => format!("The Eva on {name} has no sign-in yet. Run eva setup there, then try again."),
            Self::OwnAddress => format!("The Eva on {name} can only be opened at its own web address."),
            Self::At(address) => format!("The Eva on {name} can only be opened at its own web address: {address}"),
            Self::TooOld => eva_machines::other_eva::Problem::TooOld.text(name),
            Self::Failed => format!("The Eva on {name} could not make a sign-in. Try again."),
        }
    }
}

/// Read what the other Eva answered. It is data from another computer.
pub(super) fn read(answer: &Value) -> Result<(String, u16), No> {
    if answer["ok"] == true {
        // Letters and digits only, because it becomes part of an address.
        let code = answer["code"].as_str().filter(|code| (16..=64).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_alphanumeric()));
        let port = answer["port"].as_u64().and_then(|port| u16::try_from(port).ok()).filter(|port| *port > 0);
        return code.zip(port).map(|(code, port)| (code.to_owned(), port)).ok_or(No::Failed);
    }
    Err(match answer["no"].as_str() {
        Some("no_token") => No::Token,
        Some("own_address") => match answer["address"].as_str().and_then(|address| eva_pair::validate_url(address).ok()) {
            Some(address) => No::At(address),
            None => No::OwnAddress,
        },
        Some("failed") => No::Failed,
        // An Eva that does not know the question answers that she cannot read it.
        _ => No::TooOld,
    })
}

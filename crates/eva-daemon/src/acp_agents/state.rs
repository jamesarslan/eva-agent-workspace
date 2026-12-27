//! Which of these agents are here and whether they can answer: the door for a page or a command that
//! lists them. Reading the list starts no program. A check starts one agent in an empty folder, says
//! hello and opens a conversation; no message is sent, so nothing is used of a plan.
use std::path::Path;

use eva_acp::{Offer, Program};
use serde_json::{json, Value};

use super::ANSWERS;
use crate::agent_profiles::host::{self, SignIn};

pub(crate) struct Looked {
    pub sign_in: SignIn,
    pub models: Vec<Offer>,
    pub version: String,
    /// What the agent said when it could not open a conversation.
    pub said: String,
}

/// Every agent with its state. `sign_in` is `missing` when it is not installed, `not_checked`,
/// `signed_in` when it opened a conversation, `signed_out`, or `unclear`.
pub(crate) fn list() -> Vec<Value> {
    Program::ALL
        .into_iter()
        .map(|program| {
            let known = host::view(program.id());
            let install = program.install();
            json!({
                "id": program.id(),
                "label": program.label(),
                "program": program.binary(),
                "installed": known["installed"],
                "version": known["version"],
                "sign_in": known["sign_in"],
                "said": known["said"],
                "checked_at": known["checked_at"],
                "models": known["models"],
                "login": program.login(),
                "logout": program.logout(),
                "accounts": program.accounts(),
                "install": {"page": install.page, "unix": install.unix, "windows": install.windows},
                "plans": program.looks().is_some(),
                "tried_with_an_account": program.tried_with_an_account(),
            })
        })
        .collect()
}

/// Ask the agent itself. It takes seconds, so it belongs on a thread that may wait.
pub(crate) fn look(program: Program, bin: &Path) -> Looked {
    let found = eva_programs::probe::probe_acp(
        eva_programs::Agent::Acp(program),
        bin,
        crate::VERSION,
        ANSWERS,
        0,
    );
    let sign_in = match found.sign_in {
        eva_programs::SignIn::Yes => SignIn::Yes,
        eva_programs::SignIn::No => SignIn::No,
        eva_programs::SignIn::Unclear => SignIn::Unclear,
    };
    let models = found
        .models
        .into_iter()
        .map(|m| Offer { id: m.id, name: m.label })
        .collect();
    Looked { sign_in, models, version: found.version, said: found.said }
}

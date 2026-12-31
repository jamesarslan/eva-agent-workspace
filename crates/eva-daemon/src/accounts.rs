//! Browser consent for fixed providers. Grants stay with the selected host.
use crate::AppState;
use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use eva_plugins::{
    inbox::{Inbox, Pending},
    PluginStore,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    List,
    Check {
        account: String,
    },
    Begin {
        provider: String,
        label: String,
    },
    Finish {
        state: String,
        browser: String,
        code: String,
    },
    Icloud {
        label: String,
        username: String,
        password: String,
    },
}

struct Wait {
    expires: Instant,
    actor: String,
    origin: String,
    label: String,
    browser: String,
    flow: Pending,
}
#[derive(Default)]
struct Waits(HashMap<String, Wait>);
const AGAIN: &str = "Return to Accounts and start sign-in again.";
impl Waits {
    fn insert(&mut self, state: String, wait: Wait) -> Result<(), &'static str> {
        self.0.retain(|_, w| w.expires > Instant::now());
        if self.0.len() >= 16 {
            return Err("Too many sign-ins in progress. Try again in ten minutes.");
        }
        self.0.insert(state, wait);
        Ok(())
    }
    fn claim(
        &mut self,
        state: &str,
        browser: &str,
        origin: &str,
        actor: &str,
    ) -> Result<Wait, &'static str> {
        self.0
            .get(state)
            .filter(|w| {
                w.actor == actor
                    && w.browser == browser
                    && w.origin == origin
                    && w.expires > Instant::now()
            })
            .ok_or(AGAIN)?;
        self.0.remove(state).ok_or(AGAIN)
    }
}
static PENDING: LazyLock<Mutex<Waits>> = LazyLock::new(Default::default);
fn label_of(label: String) -> Result<String, &'static str> {
    let s = label.trim();
    if s.is_empty() || s.chars().count() > 60 || s.chars().any(char::is_control) {
        return Err("Use an account label of 1 to 60 characters.");
    }
    Ok(s.into())
}
fn run(st: AppState, actor: String, origin: String, action: Action) -> Result<Value, &'static str> {
    let dir = st.db.data_dir();
    let store = PluginStore::open_default(&dir).map_err(|_| "Eva could not open Accounts.")?;
    let id = match action {
        Action::List => {
            let providers = ["gmail-read", "outlook-read", "slack"]
                .into_iter()
                .filter(|id| Pending::configured(&dir, id, &origin))
                .collect::<Vec<_>>();
            return Ok(json!({"configured":providers}));
        }
        Action::Begin { provider, label } => {
            let label = label_of(label)?;
            let (flow, open, state, browser) = Pending::begin(&dir, &provider, &origin)?;
            let wait = Wait {
                actor,
                origin,
                label,
                browser: browser.clone(),
                flow,
                expires: Instant::now() + Duration::from_secs(600),
            };
            PENDING
                .lock()
                .map_err(|_| AGAIN)?
                .insert(state.clone(), wait)?;
            return Ok(json!({"open":open,"state":state,"browser":browser}));
        }
        Action::Finish {
            state,
            browser,
            code,
        } => {
            let wait = PENDING
                .lock()
                .map_err(|_| AGAIN)?
                .claim(&state, &browser, &origin, &actor)?;
            wait.flow.finish(&store, &code, &wait.label)?
        }
        Action::Icloud {
            label,
            username,
            password,
        } => {
            let label = label_of(label)?;
            let username = username.trim().to_owned();
            let password = password.trim().to_owned();
            if password.len() != 19
                || password.split('-').count() != 4
                || !password
                    .split('-')
                    .all(|s| s.len() == 4 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
            {
                return Err(
                    "Use an Apple app-specific password with four groups of four characters.",
                );
            }
            Inbox::new("icloud-read", username.clone(), password.clone())?.verify()?;
            store
                .save_unassigned_account(
                    "icloud-read",
                    &label,
                    &[("username".into(), username)].into(),
                    &[("password".into(), password)].into(),
                )
                .map_err(|_| "Check the account name and vault.")?
                .id
        }
        Action::Check { account } => {
            let message = store.verify_inbox_account(&account)?;
            st.db
                .append_audit(&actor, "account_check", &format!("account={account}"));
            return Ok(json!({"verified":true,"message":message}));
        }
    };
    st.db
        .append_audit(&actor, "account_connected", &format!("account={id}"));
    eva_local::invalidate_plugins_cache();
    Ok(
        json!({"account":id,"message":"Connected and verified. Choose who may use this account in Plugins."}),
    )
}
pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(action): Json<Action>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !crate::asking_off::owner_here(&st.cfg, peer.clone(), &headers, &actor)
        && !crate::work_access::chat_owner(&st, peer, &headers, true).await
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(origin) = headers
        .get("origin")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
    else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let result = tokio::task::spawn_blocking(move || run(st, actor, origin, action))
        .await
        .unwrap_or(Err(
            "Connection interrupted. Check Plugins before trying again.",
        ));
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error":e}))).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_reply_requires_the_initiating_tab_origin_and_actor_once() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("account-clients.json");
        let origin = "https://example.com";
        std::fs::write(
            &file,
            json!({"origin":origin,"gmail":{"id":"demo","secret":"demo-secret"}}).to_string(),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let (flow, _, state, browser) = Pending::begin(tmp.path(), "gmail-read", origin).unwrap();
        let mut waits = Waits::default();
        waits
            .insert(
                state.clone(),
                Wait {
                    expires: Instant::now() + Duration::from_secs(30),
                    actor: "owner".into(),
                    label: "Inbox".into(),
                    origin: origin.into(),
                    browser: browser.clone(),
                    flow,
                },
            )
            .unwrap();
        assert!(waits.claim(&state, "other", origin, "owner").is_err());
        assert!(waits.claim(&state, &browser, origin, "other").is_err());
        assert!(waits
            .claim(&state, &browser, "https://other.example.com", "owner")
            .is_err());
        assert!(waits.claim(&state, &browser, origin, "owner").is_ok());
        assert!(waits.claim(&state, &browser, origin, "owner").is_err());
    }
}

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
    GmailPassword {
        #[serde(default)]
        enabled_for_eva: bool,
        label: String,
        username: String,
        password: String,
    },
    GmailFromImap {
        account: String,
        label: String,
    },
    UseInEva {
        account: String,
        enabled: bool,
    },
    Begin {
        #[serde(default)]
        enabled_for_eva: bool,
        provider: String,
        label: String,
    },
    Finish {
        state: String,
        browser: String,
        code: String,
    },
    Icloud {
        #[serde(default)]
        enabled_for_eva: bool,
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
    enabled_for_eva: bool,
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
    // Older clients never displayed the sharing choice. Leave those grants off.
    // For OAuth bind it to the initiating request, never to the return page.
    let mut share = false;
    let id = match action {
        Action::List => {
            let providers = ["gmail-read", "outlook-read", "slack"]
                .into_iter()
                .filter(|id| Pending::configured(&dir, id, &origin))
                .collect::<Vec<_>>();
            return Ok(json!({
                "configured": providers,
                "supports_eva_access": true,
                "setup": {
                    "gmail-read": "https://console.cloud.google.com/auth/clients",
                    "gmail-imap-read": "https://myaccount.google.com/apppasswords",
                    "outlook-read": "https://entra.microsoft.com/",
                    "slack": "https://api.slack.com/apps",
                    "icloud-read": "https://account.apple.com/"
                }
            }));
        }
        Action::Begin {
            provider,
            label,
            enabled_for_eva,
        } => {
            let label = label_of(label)?;
            let (flow, open, state, browser) = Pending::begin(&dir, &provider, &origin)?;
            let wait = Wait {
                actor,
                origin,
                label,
                browser: browser.clone(),
                enabled_for_eva,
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
            share = wait.enabled_for_eva;
            wait.flow.finish(&store, &code, &wait.label)?
        }
        Action::Icloud {
            label,
            username,
            password,
            enabled_for_eva,
        } => {
            share = enabled_for_eva;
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
        Action::GmailPassword {
            label,
            username,
            password,
            enabled_for_eva,
        } => {
            share = enabled_for_eva;
            let label = label_of(label)?;
            let user = username.trim().to_owned();
            let password = password.replace(' ', "");
            if !user.contains('@')
                || user.chars().any(char::is_control)
                || password.len() != 16
                || !password.bytes().all(|c| c.is_ascii_alphanumeric())
            {
                return Err("Enter the full Gmail address and a 16-character Google app password.");
            }
            Inbox::new("gmail-imap-read", user.clone(), password.clone())?.verify()?;
            store
                .save_unassigned_account(
                    "gmail-imap-read",
                    &label,
                    &[("username".into(), user)].into(),
                    &[("password".into(), password)].into(),
                )
                .map_err(|_| "Check the account label and vault.")?
                .id
        }
        Action::GmailFromImap { account, label } => {
            let label = label_of(label)?;
            let source = store.account(&account).map_err(|_| AGAIN)?;
            if source.id != account
                || source.service != "imap"
                || source.enabled.paused
                || source.fields.get("host").map(String::as_str) != Some("imap.gmail.com")
                || source.fields.get("port").map(String::as_str) != Some("993")
            {
                return Err("Choose an active Gmail IMAP account on port 993.");
            }
            let user = source.fields.get("username").ok_or(AGAIN)?.to_owned();
            let password = store.secret(&account, "password").map_err(|_| AGAIN)?;
            Inbox::new(
                "gmail-imap-read",
                user.clone(),
                password.expose().to_owned(),
            )?
            .verify()?;
            store
                .save_unassigned_account(
                    "gmail-imap-read",
                    &label,
                    &[("username".into(), user)].into(),
                    &[("password".into(), password.expose().to_owned())].into(),
                )
                .map_err(|_| "Check the account label and vault.")?
                .id
        }
        Action::UseInEva { account, enabled } => {
            let a = store.account(&account).map_err(|_| AGAIN)?;
            if a.id != account
                || !matches!(
                    a.service.as_str(),
                    "gmail-read" | "gmail-imap-read" | "icloud-read" | "outlook-read"
                )
            {
                return Err("Choose a read-only inbox connection.");
            }
            if enabled {
                store.verify_inbox_account(&account)?;
            }
            set_reader(&store, &account, enabled)?;
            st.db.append_audit(
                &actor,
                "inbox_access",
                &format!("account={account} enabled={enabled}"),
            );
            eva_local::invalidate_plugins_cache();
            return Ok(
                json!({"message":if enabled {"Verified. Eva can check access and read recent inbox previews. No mail was opened."} else {"Inbox tools are off for Eva."}}),
            );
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
    let on = share && enable_new_reader(&store, &id).is_ok();
    if share {
        st.db.append_audit(
            &actor,
            "connector_access",
            &format!("account={id} enabled={on}"),
        );
    }
    eva_local::invalidate_plugins_cache();
    let message = match (share, on) {
        (_, true) => "Connected. Eva can read this account.",
        (true, false) => {
            "Account saved. Eva could not enable access. Choose Manage access to review it."
        }
        _ => "Connected. Choose Manage access to share this account.",
    };
    Ok(json!({"account":id,"enabled_for_eva":on,"message":message}))
}

// This runs only on a fresh, verified account. Narrow the audience and set
// the permitted read tools before switching on the engine.
fn enable_new_reader<V: eva_plugins::Vault>(
    store: &PluginStore<V>,
    id: &str,
) -> Result<(), &'static str> {
    let a = store.account(id).map_err(|_| AGAIN)?;
    if a.enabled.eva != Some(false)
        || a.enabled.only_for.is_some()
        || a.enabled.paused
        || a.enabled.harnesses.values().any(|&on| on)
        || a.enabled.freehand_chat_only
    {
        return Err(AGAIN);
    }
    if a.service != "slack" {
        return set_reader(store, id, true);
    }
    store
        .set_only_for(id, Some(eva_plugins::OnlyFor::Agents(vec!["eva".into()])))
        .map_err(|_| AGAIN)?;
    store
        .set_allowed_tools(
            id,
            &[
                "channels_me",
                "conversations_history",
                "conversations_replies",
            ],
        )
        .map_err(|_| AGAIN)?;
    store
        .set_account_engines(id, true, &Default::default())
        .map_err(|_| AGAIN)
}
// Restrict the audience before enabling the native engine. Never broaden
// an existing grant to another assistant or program.
fn set_reader<V: eva_plugins::Vault>(
    store: &PluginStore<V>,
    id: &str,
    enabled: bool,
) -> Result<(), &'static str> {
    use eva_plugins::OnlyFor;
    let a = store.account(id).map_err(|_| AGAIN)?;
    let owner = OnlyFor::Agents(vec!["eva".into()]);
    if !matches!(
        a.service.as_str(),
        "gmail-read" | "gmail-imap-read" | "icloud-read" | "outlook-read"
    ) || a.enabled.paused
        || a.enabled.only_for.as_ref().is_some_and(|who| who != &owner)
        || a.enabled.harnesses.values().any(|&on| on)
        || a.enabled.freehand_chat_only
        || a.enabled.eva != Some(false) && a.enabled.only_for.is_none()
    {
        return Err("Use Manage access for an account with other sharing choices.");
    }
    if enabled {
        store.set_only_for(id, Some(owner)).map_err(|_| AGAIN)?;
        store
            .set_allowed_tools(id, &["check_mail_access", "list_recent_mail"])
            .map_err(|_| AGAIN)?;
    }
    store
        .set_account_engines(id, enabled, &Default::default())
        .map_err(|_| AGAIN)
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
    fn new_connection_sharing_is_a_choice_for_eva_only() {
        let old: Action =
            serde_json::from_value(json!({"action":"begin","provider":"slack","label":"Team"}))
                .unwrap();
        assert!(matches!(
            old,
            Action::Begin {
                enabled_for_eva: false,
                ..
            }
        ));
        let tmp = tempfile::tempdir().unwrap();
        let store =
            PluginStore::with_default_catalog(tmp.path(), eva_plugins::MemoryVault::new()).unwrap();
        let row = store
            .save_unassigned_account(
                "slack",
                "Team",
                &Default::default(),
                &[("bot_token".into(), "demo".into())].into(),
            )
            .unwrap();
        enable_new_reader(&store, &row.id).unwrap();
        let now = store.account(&row.id).unwrap();
        assert_eq!(now.enabled.eva, Some(true));
        assert!(now.enabled.includes("eva", None));
        assert!(!now.enabled.includes("other", None));
        assert_eq!(
            now.allowed_tools,
            [
                "channels_me",
                "conversations_history",
                "conversations_replies"
            ]
        );
        assert!(enable_new_reader(&store, &row.id).is_err());
    }
    #[test]
    fn owner_can_share_only_the_read_only_inbox_with_eva_then_turn_it_off() {
        let tmp = tempfile::tempdir().unwrap();
        let store =
            PluginStore::with_default_catalog(tmp.path(), eva_plugins::MemoryVault::new()).unwrap();
        let id = store
            .save_unassigned_account(
                "gmail-imap-read",
                "Demo",
                &[("username".into(), "demo@example.com".into())].into(),
                &[("password".into(), "example-password".into())].into(),
            )
            .unwrap()
            .id;
        assert_eq!(store.account(&id).unwrap().enabled.eva, Some(false));
        set_reader(&store, &id, true).unwrap();
        let a = store.account(&id).unwrap();
        assert_eq!(a.enabled.eva, Some(true));
        assert!(a.enabled.includes("eva", None));
        assert!(!a.enabled.includes("other", None));
        assert_eq!(a.allowed_tools, ["check_mail_access", "list_recent_mail"]);
        set_reader(&store, &id, false).unwrap();
        assert_eq!(store.account(&id).unwrap().enabled.eva, Some(false));
        store
            .set_only_for(
                &id,
                Some(eva_plugins::OnlyFor::Agents(vec!["other".into()])),
            )
            .unwrap();
        assert!(set_reader(&store, &id, true).is_err());
    }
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
                    enabled_for_eva: true,
                    flow,
                },
            )
            .unwrap();
        assert!(waits.claim(&state, "other", origin, "owner").is_err());
        assert!(waits.claim(&state, &browser, origin, "other").is_err());
        assert!(waits
            .claim(&state, &browser, "https://other.example.com", "owner")
            .is_err());
        assert!(
            waits
                .claim(&state, &browser, origin, "owner")
                .unwrap()
                .enabled_for_eva
        );
        assert!(waits.claim(&state, &browser, origin, "owner").is_err());
    }
}

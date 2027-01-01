use super::*;
use axum::{
    extract::{rejection::JsonRejection, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde_json::{json, Value};

const INVALID: &str =
    "Check the account and try again. Enter credentials only in the matching fields.";
const MISSING: &str = "That connection changed. Refresh Messaging and try again.";
const CONFIRM: &str = "Review which projects can be used, then confirm the connection.";
const CANNOT: &str = "Sign into this computer to manage messaging.";

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
struct Form {
    kind: Option<Kind>,
    label: String,
    token: String,
    phone_id: String,
    owner_number: String,
    verify_token: String,
    app_secret: String,
    project_ids: Vec<String>,
    confirm: bool,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    Existing {
        expected_peer: String,
        expected_bot: String,
        confirm: bool,
        project_ids: Vec<String>,
    },
    Approve {
        id: String,
        peer_hint: String,
    },
    Projects {
        id: String,
        expected_project_ids: Vec<String>,
        project_ids: Vec<String>,
        #[serde(default)]
        expected_show_progress: bool,
        #[serde(default)]
        show_progress: bool,
    },
    Disconnect {
        id: String,
    },
}

fn reject(status: StatusCode, error: &'static str) -> Response {
    (status, Json(json!({"error": error}))).into_response()
}

fn tag_valid(s: &str, a: usize, b: usize) -> bool {
    (a..=b).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub(super) fn digits(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}

fn checked_folders(hub: &Hub, project_ids: &[String]) -> Result<Vec<String>> {
    let mut ids = project_ids.to_vec();
    ids.sort();
    ids.dedup();
    if ids.len() > 32 || ids.len() != project_ids.len() {
        return Err(CONFIRM);
    }
    for id in &ids {
        if !crate::projects::get_project(&hub.st.db, id)
            .map_err(|_| NO_STORAGE)?
            .is_some_and(|p| conversation::available(&p))
        {
            return Err("A project is unavailable. Refresh and choose its folder again.");
        }
    }
    Ok(ids)
}

impl Form {
    fn check(&self, hub: &Hub) -> Result<(Link, Keys)> {
        if !self.confirm {
            return Err(CONFIRM);
        }
        let kind = self.kind.ok_or(INVALID)?;
        let label = self.label.trim();
        if label.is_empty()
            || label.chars().count() > 40
            || label.chars().any(char::is_control)
            || hub.st.db.secrets_vault.scrub_output(label) != label
            || [
                self.token.trim(),
                self.app_secret.trim(),
                self.verify_token.trim(),
            ]
            .iter()
            .any(|secret| !secret.is_empty() && label.contains(secret))
        {
            return Err("Choose a short display name without credentials.");
        }
        let ids = checked_folders(hub, &self.project_ids)?;
        let mut link = Link {
            id: Uuid::new_v4().simple().to_string(),
            kind,
            label: label.into(),
            remote_id: String::new(),
            bot_name: String::new(),
            project_ids: ids,
            show_progress: false,
            scope_revision: 0,
            created: Utc::now().timestamp(),
            peer: String::new(),
            existing: false,
        };
        let keys = Keys {
            token: self.token.trim().into(),
            app_secret: self.app_secret.trim().into(),
            verify_token: self.verify_token.trim().into(),
        };
        match kind {
            Kind::Telegram => {
                if hub.legacy() {
                    return Err("This computer already uses its original Telegram configuration. Keep using that bot or turn it off first.");
                }
                let (bot, key) = keys.token.split_once(':').ok_or(INVALID)?;
                if !digits(bot, 1, 20)
                    || !tag_valid(key, 20, 128)
                    || !keys.app_secret.is_empty()
                    || !keys.verify_token.is_empty()
                    || !self.phone_id.is_empty()
                    || !self.owner_number.is_empty()
                {
                    return Err(INVALID);
                }
                link.remote_id = bot.into();
            }
            Kind::Whatsapp => {
                let phone = self.phone_id.trim();
                let num = self.owner_number.trim().trim_start_matches('+');
                if !digits(phone, 1, 24)
                    || !digits(num, 7, 15)
                    || self.owner_number.trim().starts_with("++")
                    || !tag_valid(&keys.verify_token, 24, 128)
                    || !(16..=256).contains(&keys.app_secret.len())
                    || !keys.app_secret.bytes().all(|b| b.is_ascii_graphic())
                    || !(16..=4096).contains(&keys.token.len())
                    || !keys.token.bytes().all(|b| b.is_ascii_graphic())
                    || keys.app_secret == keys.token
                    || keys.verify_token == keys.token
                    || keys.verify_token == keys.app_secret
                {
                    return Err(INVALID);
                }
                link.remote_id = phone.into();
                link.peer = num.into();
            }
        }
        Ok((link, keys))
    }
}

impl Hub {
    pub(super) fn report(&self) -> Result<Value> {
        let projects = crate::projects::list_projects(&self.st.db)
            .map_err(|_| NO_STORAGE)?
            .into_iter()
            .filter(conversation::available)
            .map(|p| json!({"id": p.id,"name":self.st.db.secrets_vault.scrub_output(&p.name)}))
            .collect::<Vec<_>>();
        let agents = self
            .st
            .db
            .list_dots()
            .map_err(|_| NO_STORAGE)?
            .into_iter()
            .filter(|a| conversation::enabled(&self.st.cfg, a))
            .map(|a| json!({"id":a.id,"name":self.st.db.secrets_vault.scrub_output(&a.name)}))
            .collect::<Vec<_>>();
        // The shared listener can recover without changing any saved account.
        let whatsapp_listening = self.whatsapp_listening();
        let mut accounts = Vec::new();
        for session in self.links().values() {
            let item = session.lock();
            let link = &item.link;
            let mut hint = if link.kind == Kind::Whatsapp {
                format!(
                    "•••{}",
                    link.peer
                        .get(link.peer.len().saturating_sub(4)..)
                        .unwrap_or_default()
                )
            } else {
                link.peer.clone()
            };
            let mut data = json!({"id":link.id, "kind":link.kind, "label":link.label, "project_ids":link.project_ids,"show_progress":link.show_progress});
            if link.existing {
                data["existing"] = json!(true);
            }
            if !link.bot_name.is_empty() {
                data["bot_name"] = json!(link.bot_name);
            }
            if link.kind == Kind::Whatsapp {
                data["webhook_url"] = json!(self.webhook_url(&link.id));
            }
            let (state, detail) = if item.expired() {
                ("expired", "Pairing ended. Disconnect and start again.")
            } else if link.existing && item.offline {
                ("offline", "The configured bot or owner changed. Unlink project chats and check the Telegram setup.")
            } else if item.offline {
                (
                    "offline",
                    "Connection unavailable. Check the provider and Eva’s local vault.",
                )
            } else if link.kind == Kind::Whatsapp && !whatsapp_listening {
                ("offline", "The local WhatsApp receiver is unavailable. Check that its port is free, then restart Eva.")
            } else if let Some(pair) = &item.pair {
                data["expires_at"] = json!(chrono::DateTime::from_timestamp(
                    link.created + PAIR_SECONDS,
                    0
                )
                .map(|d| d.to_rfc3339()));
                if pair.candidate.is_empty() {
                    data["pair_url"] = json!(format!(
                        "https://t.me/{}?start={}",
                        link.bot_name, pair.code
                    ));
                    (
                        "pairing",
                        "Open the private link and press Start in Telegram.",
                    )
                } else {
                    hint.clone_from(&pair.candidate);
                    (
                        "confirm",
                        "Confirm only the Telegram user who just pressed Start.",
                    )
                }
            } else if item.send_failed {
                ("offline","The last reply could not be sent. Check the connection and send /where to try again.")
            } else if item.waiting {
                (
                    "checking",
                    "Point Meta at the webhook, verify it and subscribe to messages.",
                )
            } else if item.link.kind == Kind::Whatsapp && !item.verified {
                (
                    "checking",
                    "Waiting for a signed message from the chosen number.",
                )
            } else if link.existing {
                ("ready","Send /chat for help or /chat followed by a question. Your other messages still go to the original assistant.")
            } else {
                ("ready", "Private chat. Send /help to begin.")
            };
            data["peer_hint"] = json!(hint);
            data["state"] = json!(state);
            data["detail"] = json!(detail);
            accounts.push(data);
        }
        accounts.sort_by_key(|a| a["label"].as_str().unwrap_or("").to_lowercase());
        #[cfg(unix)]
        let device = self.st.db.whatsapp.report();
        #[cfg(not(unix))]
        let device = Value::Null;
        Ok(
            json!({"device":device,"preview":false, "can_connect":self.can_connect(),
            "linked_whatsapp": *self.linked.lock().unwrap_or_else(|e| e.into_inner()),
            "legacy_telegram":self.legacy(), "existing_telegram":self.existing_option(), "projects":projects,"agents":agents,"accounts":accounts}),
        )
    }

    async fn connect(&self, mut link: Link, keys: Keys) -> Result<()> {
        {
            let links = self.links();
            if links.len() >= CAPACITY {
                return Err("Disconnect an unused channel first. Eva supports eight connections.");
            }
            for s in links.values() {
                let old = &s.lock().link;
                if link.destination() == old.destination() {
                    return Err("That bot or phone number ID already has a connection.");
                }
                if old.label.to_lowercase() == link.label.to_lowercase() {
                    return Err("Choose a different display name for this connection.");
                }
            }
        }
        let clients = Arc::clone(&self.clients);
        let (mut link, keys) = tokio::task::spawn_blocking(move || {
            if !link.existing {
                clients.check(&mut link, &keys)?;
            }
            Result::Ok((link, keys))
        })
        .await
        .map_err(|_| INVALID)??;
        if link.kind == Kind::Whatsapp {
            self.ensure_listener().await?;
        }
        link.created = Utc::now().timestamp();
        let db = self.st.db.clone();
        let result = tokio::task::spawn_blocking(move || {
            link.save_new(&db, &keys)?;
            Ok((link, keys))
        })
        .await
        .map_err(|_| NO_STORAGE)?;
        let (link, keys) = match result {
            Ok(data) => data,
            Err(e) => {
                self.close_unused_listener();
                return Err(e);
            }
        };
        let id = link.id.clone();
        let session = Session::new(link, true);
        self.links().insert(id.clone(), session.clone());
        self.start(session, keys);
        self.st.db.append_audit("messaging", "connected", &id);
        Ok(())
    }

    async fn edit_link(&self, action: Edit) -> Result<()> {
        let session_for = |id: &str| self.links().get(id).cloned().ok_or(MISSING);
        match action {
            Edit::Existing {
                expected_peer,
                expected_bot,
                confirm,
                project_ids,
            } => {
                if !confirm {
                    return Err(CONFIRM);
                }
                let allowed = checked_folders(self, &project_ids)?;
                let link = self.existing_link(&expected_bot, &expected_peer, allowed)?;
                return self.connect(link, Keys::default()).await;
            }
            Edit::Approve { id, peer_hint } => {
                let session = session_for(&id)?;
                let mut live = session.lock();
                if live.expired()
                    || live.offline
                    || live.link.enabled()
                    || !digits(&peer_hint, 1, 20)
                    || !live
                        .pair
                        .as_ref()
                        .is_some_and(|pair| pair.candidate == peer_hint)
                {
                    return Err("That Telegram request changed or expired. Refresh Messaging and check the number.");
                }
                live.link.confirm(&self.st.db, &peer_hint)?;
                live.pair = None;
                self.st.db.append_audit("messaging", "paired", &id);
            }
            Edit::Projects {
                id,
                expected_project_ids,
                project_ids,
                expected_show_progress,
                show_progress,
            } => {
                let session = session_for(&id)?;
                let _guard = session.serial.lock().await;
                let allowed = checked_folders(self, &project_ids)?;
                let mut live = session.lock();
                if session.closed()
                    || !live.link.enabled()
                    || live.link.project_ids != expected_project_ids
                    || live.link.show_progress != expected_show_progress
                {
                    return Err(MISSING);
                }
                let show_progress = show_progress && !allowed.is_empty();
                if allowed != live.link.project_ids || show_progress != live.link.show_progress {
                    let mut next = live.link.clone();
                    next.show_progress = show_progress;
                    next.project_ids = allowed;
                    live.link.replace(&self.st.db, next)?;
                    // A request already handed to a provider may finish. Suppress
                    // its reply rather than continuing in a changed scope.
                    if let Some(task) = &live.active {
                        task.stop();
                    }
                    self.st
                        .db
                        .append_audit("messaging", "projects_changed", &id);
                }
            }
            Edit::Disconnect { id } => {
                let session = session_for(&id)?;
                session.close();
                let _guard = session.serial.lock().await;
                let db = self.st.db.clone();
                let link = session.lock().link.clone();
                let result = tokio::task::spawn_blocking(move || link.remove(&db))
                    .await
                    .map_err(|_| NO_STORAGE)?;
                if let Err(e) = result {
                    session.lock().offline = true;
                    return Err(e);
                }
                self.links().remove(&id);
                self.close_unused_listener();
                self.st.db.append_audit("messaging", "disconnected", &id);
            }
        }
        Ok(())
    }

    pub(super) async fn apply(&self, input: Value) -> Result<()> {
        let _guard = self.edit.lock().await;
        if !self.can_connect() {
            return Err(CANNOT);
        }
        if !input.is_object() {
            return Err(INVALID);
        }
        #[cfg(unix)]
        if matches!(
            input["action"].as_str(),
            Some("link_phone" | "phone_senders" | "unlink_phone")
        ) {
            return self.st.db.whatsapp.edit(self, &input);
        }
        if input.get("action").is_some() {
            return self
                .edit_link(serde_json::from_value(input).map_err(|_| INVALID)?)
                .await;
        }
        let (link, keys) = serde_json::from_value::<Form>(input)
            .map_err(|_| INVALID)?
            .check(self)?;
        self.connect(link, keys).await
    }

    fn response(&self, phone_owner: bool) -> Response {
        match self.report() {
            Ok(mut v) => {
                if !phone_owner {
                    v["device"] = Value::Null;
                }
                let mut r = Json(v).into_response();
                r.headers_mut().insert(
                    axum::http::header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("no-store"),
                );
                r
            }
            Err(err) => reject(StatusCode::INTERNAL_SERVER_ERROR, err),
        }
    }
}

async fn phone_owner(
    hub: &Hub,
    peer: crate::asking_off::Peer,
    headers: &HeaderMap,
    write: bool,
) -> bool {
    let mut local = headers.clone();
    if !write && !local.contains_key("origin") {
        if let Some(origin) = local
            .get("host")
            .and_then(|v| v.to_str().ok())
            .and_then(|h| format!("http://{h}").parse().ok())
        {
            local.insert("origin", origin);
        }
    }
    crate::agent_spaces::same_desktop(peer.clone(), &local)
        || crate::work_access::chat_owner(&hub.st, peer, headers, write).await
}

pub(super) async fn status(
    State(hub): State<Hub>,
    peer: crate::asking_off::Peer,
    headers: HeaderMap,
) -> Response {
    if let Err(r) = crate::work_sessions_api::check_owner(&hub.st.cfg, &headers) {
        return r;
    }
    hub.response(phone_owner(&hub, peer, &headers, false).await)
}

pub(super) async fn change(
    State(hub): State<Hub>,
    peer: crate::asking_off::Peer,
    headers: HeaderMap,
    payload: std::result::Result<Json<Value>, JsonRejection>,
) -> Response {
    if let Err(r) = crate::work_sessions_api::check_owner(&hub.st.cfg, &headers) {
        return r;
    }
    let owner = phone_owner(&hub, peer, &headers, true).await;
    update(hub, payload, owner).await
}

pub(super) async fn computer_status(State(hub): State<Hub>) -> Response {
    hub.response(true)
}

pub(super) async fn computer_change(
    State(hub): State<Hub>,
    payload: std::result::Result<Json<Value>, JsonRejection>,
) -> Response {
    update(hub, payload, true).await
}

async fn update(
    hub: Hub,
    payload: std::result::Result<Json<Value>, JsonRejection>,
    owner: bool,
) -> Response {
    let Ok(Json(input)) = payload else {
        return reject(StatusCode::BAD_REQUEST, INVALID);
    };
    if !owner
        && matches!(
            input["action"].as_str(),
            Some("phone_code" | "link_phone" | "phone_senders" | "unlink_phone")
        )
    {
        return reject(StatusCode::FORBIDDEN, CANNOT);
    }
    #[cfg(unix)]
    if input["action"] == "phone_code" && hub.can_connect() {
        let grid = hub
            .st
            .db
            .whatsapp
            .code(&input)
            .and_then(|s| eva_pair::QrMatrix::new(&s))
            .map(|code| {
                let n = code.width() as isize;
                (0..n)
                    .map(|y| {
                        (0..n)
                            .map(|x| if code.is_dark(x, y) { '1' } else { '0' })
                            .collect::<String>()
                    })
                    .collect::<Vec<_>>()
            });
        return (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(json!({"grid":grid})),
        )
            .into_response();
    }
    // Finish vault + database updates even if the browser closes during setup.
    tokio::spawn(async move {
        match hub.apply(input).await {
            Ok(()) => hub.response(owner),
            Err(err) => reject(StatusCode::BAD_REQUEST, err),
        }
    })
    .await
    .unwrap_or_else(|_| reject(StatusCode::INTERNAL_SERVER_ERROR, NO_STORAGE))
}

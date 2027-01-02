use super::*;
use crate::telegram::Tg;
use serde_json::{json, Value};
use std::time::Duration;

pub(super) trait Clients: Send + Sync {
    fn check(&self, link: &mut Link, keys: &Keys) -> Result<()>;
    fn updates(&self, keys: &Keys, offset: i64) -> Result<Value>;
    fn authorized(&self, link: &Link) -> bool {
        !link.id.starts_with("linked-")
    }
    fn send(&self, link: &Link, keys: &Keys, body: &str, current: &dyn Fn() -> bool) -> Result<()>;
    fn send_visual(
        &self,
        _link: &Link,
        _file: &eva_visuals::Rendered,
        _caption: &str,
        _current: &dyn Fn() -> bool,
    ) -> Result<()> {
        Err("Only a linked WhatsApp chat can receive this attachment.")
    }
    fn commands(&self, _link: &Link, _keys: &Keys) -> Result<()> {
        Ok(())
    }
}

pub(super) struct Official {
    telegram: &'static str,
    meta: &'static str,
}

impl Default for Official {
    fn default() -> Self {
        Self {
            telegram: "https://api.telegram.org",
            meta: "https://graph.facebook.com/v27.0",
        }
    }
}

impl Official {
    #[cfg(test)]
    pub(super) fn mock(endpoint: &'static str) -> Self {
        Self {
            telegram: endpoint,
            meta: endpoint,
        }
    }
    fn api(&self) -> ureq::Agent {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(12))
            .redirects(0)
            .build()
    }
    pub(super) fn bot(&self, keys: &Keys) -> Tg {
        Tg::new(self.telegram, &keys.token)
    }
}

impl Clients for Official {
    fn check(&self, link: &mut Link, keys: &Keys) -> Result<()> {
        match link.kind {
            Kind::Telegram => {
                let tg = self.bot(keys);
                let why = "Could not verify that bot with Telegram. Check its BotFather token.";
                let user = tg.call("getMe", &json!({})).map_err(|_| why)?;
                let name = user["username"].as_str().ok_or(why)?;
                if user["is_bot"] != true
                    || user["id"].as_i64().map(|n| n.to_string()).as_ref() != Some(&link.remote_id)
                    || !(5..=32).contains(&name.len())
                    || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    return Err(why);
                }
                let hook = tg.call("getWebhookInfo", &json!({})).map_err(|_| why)?;
                if hook["url"].as_str() != Some("") {
                    return Err(
                        "This bot already has a webhook. Choose a separate Telegram bot for Eva.",
                    );
                }
                link.bot_name = name.to_string();
            }
            Kind::Whatsapp => {
                let why = "Could not verify the phone number ID with Meta. Check the ID and access token.";
                let url = format!("{}/{}?fields=id", self.meta, link.remote_id);
                let v: Value = self
                    .api()
                    .get(&url)
                    .set("Authorization", &format!("Bearer {}", keys.token))
                    .call()
                    .map_err(|_| why)?
                    .into_json()
                    .map_err(|_| why)?;
                if v["id"].as_str() != Some(&link.remote_id) {
                    return Err(why);
                }
            }
        }
        Ok(())
    }

    fn updates(&self, keys: &Keys, offset: i64) -> Result<Value> {
        self.bot(keys)
            .call_with_timeout(
                "getUpdates",
                &json!({
                    "timeout":20, "offset":offset,"allowed_updates":["message"],"limit":50
                }),
                Duration::from_secs(30),
            )
            .map_err(|_| "Could not receive Telegram messages.")
    }

    fn commands(&self, link: &Link, keys: &Keys) -> Result<()> {
        if link.kind != Kind::Telegram {
            return Ok(());
        }
        let commands = conversation::COMMANDS
            .iter()
            .map(|(key, description)| {
                json!({
                    "command":key, "description":description
                })
            })
            .collect::<Vec<_>>();
        let target = link.peer.parse::<i64>().map_err(|_| NO_STORAGE)?;
        self.bot(keys)
            .call(
                "setMyCommands",
                &json!({
                    "scope":{"type":"chat","chat_id":target},"commands":commands,
                }),
            )
            .map(|_| ())
            .map_err(|_| "Could not show shortcuts in Telegram.")
    }

    fn send(&self, link: &Link, keys: &Keys, body: &str, current: &dyn Fn() -> bool) -> Result<()> {
        let why = "Could not send this reply.";
        if !current() {
            return Err(why);
        }
        match link.kind {
            Kind::Telegram => {
                let peer = link.peer.parse::<i64>().map_err(|_| why)?;
                let tg = if link.existing {
                    Tg::from_env()
                        .filter(|bot| bot.bot_number() == Some(&link.remote_id))
                        .ok_or(why)?
                } else {
                    self.bot(keys)
                };
                tg.call(
                    "sendMessage",
                    &json!({
                        "chat_id":peer,"text":body,"link_preview_options":{"is_disabled":true}
                    }),
                )
                .map(|_| ())
                .map_err(|_| why)
            }
            Kind::Whatsapp => {
                let url = format!("{}/{}/messages", self.meta, link.remote_id);
                let v: Value = self
                    .api()
                    .post(&url)
                    .set("Authorization", &format!("Bearer {}", keys.token))
                    .send_json(json!({"messaging_product":"whatsapp","to":link.peer,
                        "type":"text","text":{"body":body,"preview_url":false}
                    }))
                    .map_err(|_| why)?
                    .into_json()
                    .map_err(|_| why)?;
                if v["messages"][0]["id"].as_str().is_none_or(str::is_empty) {
                    return Err(why);
                }
                Ok(())
            }
        }
    }
}

pub(super) const MESSAGE_TTL: i64 = 10 * 60;
const MAX_PROMPT: usize = 4096;

pub(super) struct Incoming {
    pub id: String,
    pub peer: String,
    pub sent: i64,
    pub text: String,
}

pub(super) fn direct(update: &Value) -> Option<Incoming> {
    let m = &update["message"];
    let from = m["from"]["id"].as_i64()?;
    if m["chat"]["type"] != "private"
        || m["from"]["is_bot"] != false
        || from <= 0
        || m["chat"]["id"].as_i64() != Some(from)
        || [
            "forward_origin",
            "forward_from",
            "forward_date",
            "sender_chat",
            "via_bot",
            "business_connection_id",
        ]
        .iter()
        .any(|key| m.get(*key).is_some())
    {
        return None;
    }
    let id = update["update_id"].as_i64()?;
    if id < 0 {
        return None;
    }
    Some(Incoming {
        id: id.to_string(),
        sent: m["date"].as_i64()?,
        peer: from.to_string(),
        text: m["text"].as_str()?.trim().into(),
    })
}

fn remember(db: &EvaDb, id: &str, msg: &str) -> Result<bool> {
    let mut c = db.open_conn().map_err(|_| NO_STORAGE)?;
    let tx = c.transaction().map_err(|_| NO_STORAGE)?;
    let now = Utc::now().timestamp();
    tx.execute(
        "DELETE FROM messaging_receipts WHERE received < ?1",
        [now - 86400],
    )
    .map_err(|_| NO_STORAGE)?;
    let fresh = tx
        .execute(
            "INSERT OR IGNORE INTO messaging_receipts(link,event,received) VALUES(?1,?2,?3)",
            params![id, msg, now],
        )
        .map_err(|_| NO_STORAGE)?
        == 1;
    tx.commit().map_err(|_| NO_STORAGE)?;
    Ok(fresh)
}

fn bound(text: &str, linked: bool) -> String {
    // The linked bridge splits long text into phone messages. Other channels
    // receive just one. Keep a ceiling even when a model ignores the prompt.
    let limit = if linked { 15_360 } else { 3840 };
    let mut n = 0;
    for (i, c) in text.char_indices() {
        n += c.len_utf16();
        if n > limit {
            if linked {
                return format!("{}\n… Ask me to continue.", &text[..i]);
            }
            return format!("{}\n… Open the chat in Eva for the rest.", &text[..i]);
        }
    }
    text.to_owned()
}

pub(super) async fn reply(hub: Hub, session: Arc<Session>, link: Link, answer: String) {
    self::answer(hub, session, link, answer, None, None).await;
}

pub(super) async fn answer(
    hub: Hub,
    session: Arc<Session>,
    link: Link,
    answer: String,
    attachment: Option<visual::Attachment>,
    task: Option<eva_harness::Cancel>,
) {
    if session.closed() {
        return;
    }
    let text = bound(
        &hub.st.db.secrets_vault.scrub_output(&answer),
        link.kind == Kind::Whatsapp && link.id.starts_with("linked-"),
    );
    let s = session.clone();
    let ok = tokio::task::spawn_blocking(move || {
        // Text can carry a private note or an entire model answer. Recheck
        // it after the bridge handshake, just like an attachment.
        let current = || {
            let live = s.lock();
            !s.closed()
                && live.link.id == link.id
                && live.link.peer == link.peer
                && live.link.remote_id == link.remote_id
                && live.link.scope_revision == link.scope_revision
                && task.as_ref().is_none_or(|task| !task.is_stopped())
        };
        if !current() {
            return None;
        }
        let result = if let Some(attachment) = attachment {
            // The inbound receipt was committed before this turn started.
            // Never resend an uncertain attachment or follow it with a text
            // fallback. The bridge may already have handed both to the phone.
            if task.is_none() || link.kind != Kind::Whatsapp || !link.id.starts_with("linked-") {
                return None;
            }
            let sent = hub.clients.send_visual(&link, &attachment.file, &text, &|| {
                attachment.permitted(&hub.st.db, &link.id) && current()
            });
            let status = if sent.is_ok() {
                "The WhatsApp bridge accepted this attachment."
            } else {
                "Attachment delivery is uncertain. Check WhatsApp before trying again."
            };
            let db = &hub.st.db;
            let _ = db.open_conn().and_then(|c| {
                db.add_notice(
                    &c,
                    attachment.message,
                    crate::db::MessageNotice::new("phone_delivery", status),
                )
            });
            sent
        } else {
            s.keys
                .get()
                .ok_or(NO_VAULT)
                .and_then(|keys| hub.clients.send(&link, keys, &text, &current))
        };
        Some((link.scope_revision, result.is_ok()))
    })
    .await;
    if let Ok(Some((revision, sent))) = ok {
        let mut live = session.lock();
        if !session.closed() && live.link.scope_revision == revision {
            live.send_failed = !sent;
        }
    }
}

/// One bounded, ordered sender per WhatsApp connection. Reserve before
/// recording receipt so a full queue can signal retry without losing a message.
/// No task retains the Hub between sends or keeps an unlinked session alive.
fn queued_reply(
    session: &Arc<Session>,
) -> Result<tokio::sync::mpsc::Permit<'_, (Hub, Link, String)>> {
    let queue = session.command_replies.get_or_init(|| {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        let target = Arc::downgrade(session);
        let mut close = session.closed.subscribe();
        tokio::spawn(async move {
            loop {
                let item = tokio::select! {
                    biased;
                    _ = close.changed() => break,
                    item = rx.recv() => item,
                };
                let (Some((hub, link, text)), Some(session)) = (item, target.upgrade()) else {
                    break;
                };
                if session.closed() {
                    break;
                }
                reply(hub, session, link, text).await;
            }
        });
        tx
    });
    queue
        .try_reserve()
        .map_err(|_| "Too many pending replies. Try again.")
}

pub(super) async fn receive(hub: &Hub, session: &Arc<Session>, msg: Incoming) -> Result<()> {
    receive_with_photo(hub, session, msg, None).await
}

pub(super) async fn receive_with_photo(
    hub: &Hub,
    session: &Arc<Session>,
    msg: Incoming,
    photo: Option<Result<Photo>>,
) -> Result<()> {
    let _guard = session.serial.lock().await;
    if session.closed() || msg.text.is_empty() || msg.id.is_empty() || msg.id.len() > 256 {
        return Ok(());
    }
    let now = Utc::now().timestamp();
    if msg.sent < now - MESSAGE_TTL || msg.sent > now + 45 {
        return Ok(());
    }
    let link = {
        let mut live = session.lock();
        if live.expired() || msg.sent < live.link.created {
            return Ok(());
        }
        if let Some(pair) = live.pair.as_mut() {
            if let Some(payload) = msg.text.strip_prefix("/start ") {
                if pair.candidate.is_empty()
                    && crate::ct_eq(payload.as_bytes(), pair.code.as_bytes())
                {
                    pair.candidate.clone_from(&msg.peer);
                    pair.code.clear();
                }
            }
            return Ok(());
        }
        if !live.link.enabled() || msg.peer != live.link.peer {
            return Ok(());
        }
        live.waiting = false;
        live.verified = true;
        live.link.clone()
    };
    let pending = (link.kind == Kind::Whatsapp)
        .then(|| queued_reply(session))
        .transpose()?;
    if !hub.clients.authorized(&link) || !remember(&hub.st.db, &link.id, &msg.id)? {
        return Ok(());
    }
    let vault = &hub.st.db.secrets_vault;
    let text = vault.obfuscate_if_enabled(&hub.st.db, &msg.text).text;
    let immediate = if msg.text.chars().count() > MAX_PROMPT {
        Some("That message is too long. Send up to 4,096 characters at once.".into())
    } else if vault.scrub_output(&text) != text {
        // Hiding secrets is off in the settings. From a phone they still stay out.
        Some("That looks like a credential. It was not sent to the model. Manage credentials in Eva’s settings.".into())
    } else {
        #[cfg(unix)]
        if link.kind == Kind::Whatsapp
            && link.id.starts_with("linked-")
            && (text == "/pdfs"
                || text.to_lowercase().starts_with("/send ")
                || text.to_lowercase().starts_with("send ") && text.to_lowercase().contains(" to "))
        {
            // Only a new, deduplicated inbound message can initiate delivery.
            // Neither the model nor a quoted chat can invoke this route.
            let db = hub.st.db.clone();
            let sender = link.clone();
            let request = text.clone();
            let origin = session.clone();
            let answer = tokio::task::spawn_blocking(move || {
                db.whatsapp.ready_request(&db, &sender, &request, &|| !origin.closed())
            })
            .await
            .unwrap_or(Some(Err("Check WhatsApp before trying again.")));
            if let Some(answer) = answer {
                if let Some(permit) = pending {
                    permit.send((hub.clone(), link, answer.unwrap_or_else(String::from)));
                }
                return Ok(());
            }
        }
        match photo {
            Some(Err(why)) => Some(why.into()),
            other => conversation::dispatch(hub, session, &link, &text, other.and_then(Result::ok)),
        }
    };
    if let Some(text) = immediate {
        if let Some(permit) = pending {
            permit.send((hub.clone(), link, text));
        } else {
            reply(hub.clone(), session.clone(), link, text).await;
        }
    }
    Ok(())
}

pub(super) fn poll(hub: Hub, session: Arc<Session>, keys: Arc<Keys>) {
    let mut close = session.closed.subscribe();
    tokio::spawn(async move {
        let mut offset = 0;
        let mut failures = 0;
        let mut commands = false;
        while !session.closed() && !session.lock().expired() {
            let client = hub.clients.clone();
            let key = keys.clone();
            let link = session.lock().link.clone();
            if !commands && link.enabled() {
                let api = client.clone();
                let k = key.clone();
                tokio::task::spawn_blocking(move || {
                    let _ = api.commands(&link, &k);
                });
                commands = true;
            }
            let result = tokio::select! {
                _ = close.changed() => break,
                response = tokio::task::spawn_blocking(move ||client.updates(&key,offset)) => response,
            };
            if session.closed() {
                break;
            }
            if let Ok(Ok(Value::Array(updates))) = result {
                failures = 0;
                session.lock().offline = false;
                for u in &updates {
                    if session.closed() {
                        break;
                    }
                    if let Some(m) = direct(u) {
                        if receive(&hub, &session, m).await.is_err() {
                            failures = 1;
                            break;
                        }
                    }
                    if let Some(n) = u["update_id"].as_i64() {
                        offset = offset.max(n.saturating_add(1));
                    }
                }
            } else {
                failures = (failures + 1).min(5);
            }
            session.lock().offline = failures > 0;
            let pause = if failures > 0 {
                Duration::from_secs(1 << failures)
            } else {
                Duration::from_millis(100)
            };
            tokio::select! {
                _ = close.changed() => break,
                _ = tokio::time::sleep(pause) => {}
            }
        }
    });
}

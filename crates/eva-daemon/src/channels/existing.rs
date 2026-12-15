//! Share the configured owner's bot without taking over its regular inbox.
//! No second poller, credential, webhook, or change to the bot's command menu.
use super::*;
use serde_json::{json, Value};

impl Hub {
    fn owner_bot(&self) -> Option<(&str, i64, &str)> {
        let cfg = &self.st.cfg.telegram;
        let bot_id = self.existing_id.as_deref()?;
        let owner = cfg.owner_chat_id;
        if !cfg.enabled || owner <= 0 || !cfg.allowed_user_ids.contains(&owner) {
            return None;
        }
        let name = cfg.bot_username.trim().trim_start_matches('@');
        let name = if name.len() <= 32
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && self.st.db.secrets_vault.scrub_output(name) == name
        {
            name
        } else {
            ""
        };
        Some((bot_id, owner, name))
    }

    pub(super) fn existing_option(&self) -> Option<Value> {
        self.owner_bot().map(|(id, owner, name)| {
            json!({"bot_id":id, "peer_hint":owner.to_string(), "bot_name":name})
        })
    }

    pub(super) fn existing_link(
        &self,
        bot: &str,
        peer: &str,
        project_ids: Vec<String>,
    ) -> Result<Link> {
        let (id, owner, name) = self
            .owner_bot()
            .filter(|(id, owner, _)| *id == bot && owner.to_string() == peer)
            .ok_or(
                "The configured Telegram owner or bot changed. Refresh Messaging and check again.",
            )?;
        Ok(Link {
            id: Uuid::new_v4().simple().to_string(),
            kind: Kind::Telegram,
            existing: true,
            remote_id: id.to_string(),
            bot_name: name.to_string(),
            label: if name.is_empty() {
                "Configured Telegram bot".into()
            } else {
                format!("@{name}")
            },
            peer: owner.to_string(),
            project_ids,
            show_progress: false,
            scope_revision: 0,
            created: Utc::now().timestamp(),
        })
    }

    pub(super) fn matches_existing(&self, link: &Link) -> bool {
        link.existing
            && link.kind == Kind::Telegram
            && self.owner_bot().is_some_and(|(id, owner, _)| {
                id == link.remote_id && owner.to_string() == link.peer
            })
    }

    /// True for project commands, even if not linked or not allowed. They
    /// must never fall through to the original action-capable assistant.
    pub(crate) async fn existing_message(
        &self,
        update: &Value,
        incoming_bot: Option<&str>,
    ) -> bool {
        let Some(text) = update["message"]["text"].as_str() else {
            return false;
        };
        let mut words = text.split_whitespace();
        let head = words.next().unwrap_or("");
        let (cmd, target) = head
            .split_once('@')
            .map(|(cmd, t)| (cmd, Some(t)))
            .unwrap_or((head, None));
        if !matches!(
            cmd,
            "/chat"
                | "/project"
                | "/projects"
                | "/workspace"
                | "/workspaces"
                | "/agent"
                | "/agents"
                | "/where"
                | "/new"
                | "/chats"
                | "/switch"
        ) {
            return false;
        }
        let Some(mut message) = transport::direct(update) else {
            return true;
        };
        let Some((id, owner, name)) = self.owner_bot() else {
            return true;
        };
        if !self.can_connect()
            || Some(id) != incoming_bot
            || owner.to_string() != message.peer
            || target.is_some_and(|t| t.is_empty() || !t.eq_ignore_ascii_case(name))
        {
            return true;
        }
        let session = self
            .links()
            .values()
            .find(|s| {
                let item = s.lock();
                self.matches_existing(&item.link) && !item.offline
            })
            .cloned();
        if let Some(session) = session {
            let rest = text.trim_start()[head.len()..].trim();
            message.text = if cmd == "/chat" {
                if rest.is_empty() {
                    "/help".into()
                } else {
                    rest.into()
                }
            } else if rest.is_empty() {
                cmd.into()
            } else {
                format!("{cmd} {rest}")
            };
            if transport::receive(self, &session, message).await.is_err() {
                session.lock().send_failed = true;
            }
        }
        true
    }
}

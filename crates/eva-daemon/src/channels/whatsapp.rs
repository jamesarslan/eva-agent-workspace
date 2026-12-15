use super::transport::{receive, Incoming};
use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::Value;

const HOOK: &str = "/webhooks/whatsapp";
const BUSY: &str = "The WhatsApp receiver needs its own free loopback port (4312). Close the other receiver first.";

impl Hub {
    pub(super) fn webhook_url(&self, id: &str) -> String {
        format!("http://127.0.0.1:{}{}/{}", self.port, HOOK, id)
    }

    pub(super) fn webhook(&self) -> Router {
        Router::new()
            .route(&format!("{HOOK}/{{id}}"), get(challenge).post(delivery))
            .layer(DefaultBodyLimit::max(256 * 1024))
            .with_state(self.clone())
    }

    pub(super) async fn ensure_listener(&self) -> Result<()> {
        if self
            .listener
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|s| !s.is_closed())
        {
            return Ok(());
        }
        let socket = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, self.port))
            .await
            .map_err(|_| {
                for s in self.links().values() {
                    let mut l = s.lock();
                    if l.link.kind == Kind::Whatsapp {
                        l.offline = true;
                    }
                }
                BUSY
            })?;
        let (stop, mut changes) = watch::channel(false);
        let app = self.webhook();
        *self.listener.lock().unwrap_or_else(|p| p.into_inner()) = Some(stop);
        tokio::spawn(async move {
            let _ = axum::serve(socket, app)
                .with_graceful_shutdown(async move {
                    let _ = changes.changed().await;
                })
                .await;
        });
        Ok(())
    }

    pub(super) fn close_unused_listener(&self) {
        if !self.has_whatsapp() {
            if let Some(close) = self
                .listener
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take()
            {
                close.send_replace(true);
            }
        }
    }

    fn receiver(&self, id: &str) -> Option<Arc<Session>> {
        let session = self.links().get(id).cloned()?;
        if session.closed() || session.lock().link.kind != Kind::Whatsapp {
            return None;
        }
        Some(session)
    }
}

async fn challenge(
    State(hub): State<Hub>,
    Path(id): Path<String>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    let no = || StatusCode::FORBIDDEN.into_response();
    let Some(session) = hub.receiver(&id) else {
        return no();
    };
    let (Some(keys), Some(mode), Some(token), Some(value)) = (
        session.keys.get(),
        q.get("hub.mode"),
        q.get("hub.verify_token"),
        q.get("hub.challenge"),
    ) else {
        return no();
    };
    if mode != "subscribe"
        || token.is_empty()
        || value.is_empty()
        || value.len() > 128
        || !value.bytes().all(|c| c.is_ascii_digit())
        || !crate::ct_eq(token.as_bytes(), keys.verify_token.as_bytes())
    {
        return no();
    }
    session.lock().waiting = false;
    (
        [(axum::http::header::CACHE_CONTROL, "no-store")],
        value.clone(),
    )
        .into_response()
}

fn verified(keys: &Keys, headers: &HeaderMap, body: &[u8]) -> bool {
    use ring::hmac;
    let mut values = headers.get_all("x-hub-signature-256").iter();
    let Some(value) = values
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("sha256="))
    else {
        return false;
    };
    if values.next().is_some()
        || value.len() != 64
        || !value.is_ascii()
        || keys.app_secret.is_empty()
    {
        return false;
    }
    let mut tag = [0u8; 32];
    for (i, b) in tag.iter_mut().enumerate() {
        let Ok(n) = u8::from_str_radix(&value[2 * i..2 * i + 2], 16) else {
            return false;
        };
        *b = n;
    }
    let key = hmac::Key::new(hmac::HMAC_SHA256, keys.app_secret.as_bytes());
    hmac::verify(&key, body, &tag).is_ok()
}

fn entries<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v[key].as_array().into_iter().flatten()
}

fn decode(data: &Value, link: &Link) -> Vec<Incoming> {
    if data["object"] != "whatsapp_business_account" {
        return vec![];
    }
    entries(data, "entry")
        .flat_map(|entry| entries(entry, "changes"))
        .filter(|change| change["field"] == "messages")
        .map(|change| &change["value"])
        .filter(|val| {
            val["messaging_product"] == "whatsapp"
                && val["metadata"]["phone_number_id"].as_str() == Some(link.remote_id.as_str())
        })
        .flat_map(|val| entries(val, "messages"))
        .filter(|m| {
            m["type"] == "text"
                && m["from"].as_str() == Some(link.peer.as_str())
                && m["context"]["forwarded"] != true
                && m["context"]["frequently_forwarded"] != true
                && m.get("group_id").is_none()
        })
        .filter_map(|m| {
            Some(Incoming {
                peer: link.peer.clone(),
                id: m["id"].as_str()?.to_owned(),
                sent: m["timestamp"].as_str()?.parse().ok()?,
                text: m["text"]["body"].as_str()?.trim().into(),
            })
        })
        .collect()
}

async fn delivery(
    State(hub): State<Hub>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let Some(s) = hub.receiver(&id) else {
        return StatusCode::FORBIDDEN;
    };
    if !s.keys.get().is_some_and(|k| verified(k, &headers, &body)) {
        return StatusCode::FORBIDDEN;
    }
    let Ok(data) = serde_json::from_slice::<Value>(&body) else {
        return StatusCode::BAD_REQUEST;
    };
    let messages = decode(&data, &s.lock().link);
    if messages.len() > 64 {
        return StatusCode::PAYLOAD_TOO_LARGE;
    }
    for m in messages {
        if receive(&hub, &s, m).await.is_err() {
            return StatusCode::SERVICE_UNAVAILABLE;
        }
    }
    StatusCode::OK
}

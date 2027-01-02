//! Optional WhatsApp linked device. The external bridge
//! owns pairing. No provider session material or public callback enters Eva.
use super::*;
pub(crate) mod device;
use ring::hmac;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::time::Duration;
use transport::{Clients, Incoming};

const OFFLINE: &str = "Check the linked device and its local bridge.";
const INVALID: &str = "Check the private linked device settings.";
const WAIT: &str = "Waiting for the local bridge and a linked phone.";
const READY: &str = "Connected. Only listed senders can start private chats.";
pub(crate) const MAX_PNG_BYTES: usize = visual::MAX_BYTES;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bridge {
    port: u16,
    token: String,
    number: String,
    allowed: Vec<String>,
    #[serde(skip)]
    source: Option<std::path::PathBuf>,
}

fn personal_id(number: &str, peer: &str) -> String {
    let id = Sha256::digest(format!("linked:{number}:{peer}"));
    format!("linked-{id:x}")
}

// A number can be reassigned. Keep the owner's transcript, but never let a
// new holder switch to it or inherit notes. Keep the independent receipts:
// a bridge replay after removal and re-addition must not start another turn.
fn retain_people<'a>(db: &EvaDb, number: &str, allowed: impl Iterator<Item = &'a str>) -> Result<()> {
    let ids = allowed.map(|peer| personal_id(number, peer)).collect::<Vec<_>>();
    let keep = serde_json::to_string(&ids).map_err(|_| NO_STORAGE)?;
    let mut c = db.open_conn().map_err(|_| NO_STORAGE)?;
    let tx = c.transaction().map_err(|_| NO_STORAGE)?;
    for sql in [
        "DELETE FROM phone_notes WHERE link GLOB 'linked-*' AND link NOT IN (SELECT value FROM json_each(?1))",
        "DELETE FROM messaging_chats WHERE link GLOB 'linked-*' AND link NOT IN (SELECT value FROM json_each(?1))",
    ] {
        tx.execute(sql, [&keep]).map_err(|_| NO_STORAGE)?;
    }
    tx.commit().map_err(|_| NO_STORAGE)
}

impl Bridge {
    // Managed devices close all old sessions on edit. External bridges
    // instead have a file the operator can replace directly.
    fn allows(&self, peer: &str) -> bool {
        self.allowed.iter().any(|n| n == peer)
            && self.source.as_ref().is_none_or(|path| {
                load(path).is_ok_and(|new| {
                    new.number == self.number
                        && new.port == self.port
                        && new.token == self.token
                        && new.allowed.iter().any(|n| n == peer)
                })
            })
    }

    fn validate(&self) -> Result<()> {
        if self.port < 1024
            || !(32..=256).contains(&self.token.len())
            || !self.token.bytes().all(|b| b.is_ascii_graphic())
            || !api::digits(&self.number, 7, 15)
            || !(1..=CAPACITY).contains(&self.allowed.len())
            || self.allowed.iter().enumerate().any(|(i, n)| {
                !api::digits(n, 7, 15) || n == &self.number || self.allowed[..i].contains(n)
            })
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn sessions(&self) -> BTreeMap<String, Arc<Session>> {
        self.allowed
            .iter()
            .map(|peer| {
                // Stable across restarts and list reordering, distinct for every
                // device-and-sender pair. Don't put phone numbers in actor IDs.
                let link = Link {
                    id: personal_id(&self.number, peer),
                    kind: Kind::Whatsapp,
                    label: format!("Linked · …{}", &peer[peer.len() - 4..]),
                    peer: peer.clone(),
                    remote_id: self.number.clone(),
                    bot_name: String::new(),
                    project_ids: Vec::new(),
                    show_progress: false,
                    scope_revision: 0,
                    created: Utc::now().timestamp() - transport::MESSAGE_TTL,
                    existing: false,
                };
                let session = Session::new(link, false);
                let _ = session.keys.set(Arc::new(Keys::default()));
                (peer.clone(), session)
            })
            .collect()
    }

    fn incoming(&self, event: &Value) -> Option<Incoming> {
        let sender = event["senderId"].as_str()?;
        let peer = sender.strip_suffix("@s.whatsapp.net")?;
        let chat = event["chatId"].as_str()?;
        let bot = format!("{}@s.whatsapp.net", self.number);
        let image = event["hasMedia"] == true
            && event["mediaType"] == "image"
            && event["nativeType"] == "imageMessage";
        if !self.allows(peer)
            || !event["botIds"].as_array()?.iter().any(|n| n == &bot)
            || event["isGroup"] != false
            || event["fromOwner"] != false
            || event["readReceiptKey"]["fromMe"] != false
            || !(image
                || event["hasMedia"] == false
                    && matches!(
                        event["nativeType"].as_str()?,
                        "conversation" | "extendedTextMessage"
                    ))
            || !(chat == sender
                || chat
                    .strip_suffix("@lid")
                    .is_some_and(|s| api::digits(s, 1, 24)))
        {
            return None;
        }
        let id = message_id(event)?;
        if event["readReceiptKey"].get("id").is_some_and(|key| key.as_str() != Some(id)) {
            return None;
        }
        let time = &event["timestamp"];
        Some(Incoming {
            peer: peer.into(),
            id: id.into(),
            sent: time.as_i64().or_else(|| time.as_str()?.parse().ok())?,
            text: if image {
                let caption = event["body"].as_str().unwrap_or("").trim();
                if caption.is_empty() {
                    "Please describe and analyze this photo.".into()
                } else {
                    format!("Photo question: {caption}")
                }
            } else {
                event["body"].as_str()?.trim().into()
            },
        })
    }

    // Ask the loopback listener for its authentication proof before disclosing
    // the bridge token. Never follow a redirect or use a system proxy.
    fn request(&self, path: &str, body: Option<Value>) -> Result<Value> {
        self.request_if(path, body, &|| true)
    }

    fn request_if(
        &self,
        path: &str,
        body: Option<Value>,
        current: &dyn Fn() -> bool,
    ) -> Result<Value> {
        let client = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .timeout(Duration::from_secs(8))
            .redirects(0)
            .build();
        let base = format!("http://127.0.0.1:{}", self.port);
        let nonce = Uuid::new_v4().simple().to_string();
        let proof = read(
            client
                .get(&format!("{base}/auth-proof"))
                .set("X-Hermes-Bridge-Challenge", &nonce)
                .call(),
        )?;
        let hex = proof["authProof"]
            .as_str()
            .filter(|s| s.len() == 64 && s.is_ascii())
            .ok_or(OFFLINE)?;
        let mut tag = [0; 32];
        for (i, b) in tag.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| OFFLINE)?;
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, self.token.as_bytes());
        hmac::verify(&key, nonce.as_bytes(), &tag).map_err(|_| OFFLINE)?;
        // The sender may have been removed while the bridge was responding.
        if !current() {
            return Err(INVALID);
        }
        let url = format!("{base}/{path}");
        let auth = format!("Bearer {}", self.token);
        read(match body {
            Some(data) => client
                .post(&url)
                .set("Authorization", &auth)
                .send_json(data),
            None => client.get(&url).set("Authorization", &auth).call(),
        })
    }
}

/// Keep one private temporary copy only for the duration of a send. Neither
/// the file path nor the extension comes from a chat or a model response.
struct Media {
    file: tempfile::NamedTempFile,
    kind: &'static str,
}

impl Media {
    fn new(mime: &str, bytes: &[u8]) -> Result<Self> {
        let (kind, suffix) = match mime {
            "image/png"
                if bytes.len() <= MAX_PNG_BYTES
                    && eva_files::image_type(bytes) == Some("image/png") =>
            {
                ("image", ".png")
            }
            "application/pdf" if eva_files::is_pdf(bytes) => ("document", ".pdf"),
            _ => return Err(INVALID),
        };
        let mut file = tempfile::Builder::new()
            .suffix(suffix)
            .tempfile()
            .map_err(|_| NO_STORAGE)?;
        file.write_all(bytes).map_err(|_| NO_STORAGE)?;
        Ok(Self { file, kind })
    }

    fn send(
        &self,
        bridge: &Bridge,
        peer: &str,
        name: &str,
        caption: Option<&str>,
        current: &dyn Fn() -> bool,
    ) -> Result<()> {
        let data = json!({"chatId":format!("{peer}@s.whatsapp.net"),"mediaType":self.kind,
            "filePath":self.file.path(),"fileName":name,"caption":caption});
        let reply = bridge.request_if("send-media", Some(data), &|| {
            bridge.allows(peer) && current()
        })?;
        accepted(&reply)
    }
}

fn message_id(value: &Value) -> Option<&str> {
    value["messageId"].as_str().filter(|id| {
        !id.is_empty() && id.len() <= 256 && !id.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

fn accepted(reply: &Value) -> Result<()> {
    if reply["success"] == true && reply["error"].is_null() && message_id(reply).is_some() {
        Ok(())
    } else {
        Err(OFFLINE)
    }
}

fn read(response: std::result::Result<ureq::Response, ureq::Error>) -> Result<Value> {
    let response = response.map_err(|_| OFFLINE)?;
    if response.status() != 200 {
        return Err(OFFLINE);
    }
    serde_json::from_reader(response.into_reader().take(4 * 1024 * 1024)).map_err(|_| OFFLINE)
}

impl Clients for Bridge {
    fn check(&self, _: &mut Link, _: &Keys) -> Result<()> {
        Err(INVALID) // only the operator can configure this bridge
    }
    fn updates(&self, _: &Keys, _: i64) -> Result<Value> {
        let health = self.request("health", None)?;
        if health["status"] != "connected" || health["healthy"] != true {
            return Err(OFFLINE);
        }
        self.request("messages", None)
    }
    fn authorized(&self, link: &Link) -> bool {
        link.kind == Kind::Whatsapp
            && link.remote_id == self.number
            && link.id == personal_id(&self.number, &link.peer)
            && self.allows(&link.peer)
    }
    fn send(&self, link: &Link, _: &Keys, text: &str, current: &dyn Fn() -> bool) -> Result<()> {
        let data = json!({"chatId":format!("{}@s.whatsapp.net",link.peer),"message":text});
        let reply = self.request_if("send", Some(data), &|| self.authorized(link) && current())?;
        accepted(&reply)
    }
    fn send_visual(
        &self,
        link: &Link,
        file: &eva_visuals::Rendered,
        caption: &str,
        current: &dyn Fn() -> bool,
    ) -> Result<()> {
        if !self.authorized(link)
            || file.bytes.len() > visual::MAX_BYTES
            || caption.encode_utf16().count() > visual::MAX_CAPTION
        {
            return Err(INVALID);
        }
        let media = Media::new(file.mime, &file.bytes)?;
        media.send(self, &link.peer, file.filename, Some(caption), current)
    }
}

type Status = Arc<Mutex<Option<&'static str>>>;

pub(super) fn start(host: &Hub) {
    let Some(path) = std::env::var_os("EVA_LINKED_WHATSAPP") else {
        device::restore(host);
        return;
    };
    let status = host.linked.clone();
    let Ok(bridge) = load(std::path::Path::new(&path)) else {
        *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(INVALID);
        return;
    };
    if retain_people(&host.st.db, &bridge.number, bridge.allowed.iter().map(String::as_str)).is_err() {
        *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(NO_STORAGE);
        return;
    }
    let bridge = Arc::new(bridge);
    // Keep these connections out of both the Meta webhook and the dashboard's
    // writable link map. Each peer has an independent queue, stop and history.
    let hub = Hub::new(host.st.clone(), bridge.clone(), 0);
    let peers = bridge.sessions();
    *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(WAIT);
    tokio::spawn(poll(hub, bridge, peers, status, None));
}

fn load(path: &std::path::Path) -> Result<Bridge> {
    use std::os::unix::fs::MetadataExt;
    let info = path.symlink_metadata().map_err(|_| INVALID)?;
    if !path.is_absolute()
        || !info.is_file()
        || info.len() > 8192
        || info.mode() & 0o077 != 0
        || info.nlink() != 1
    {
        return Err(INVALID);
    }
    let mut bridge: Bridge =
        serde_json::from_slice(&std::fs::read(path).map_err(|_| INVALID)?).map_err(|_| INVALID)?;
    bridge.validate()?;
    bridge.source = Some(path.to_owned());
    Ok(bridge)
}

async fn poll(
    hub: Hub,
    bridge: Arc<Bridge>,
    peers: BTreeMap<String, Arc<Session>>,
    status: Status,
    images: Option<&std::path::Path>,
) {
    loop {
        let client = bridge.clone();
        let result = tokio::task::spawn_blocking(move || client.updates(&Keys::default(), 0)).await;
        let mut detail = WAIT;
        let mut delay = 5;
        if let Ok(Ok(Value::Array(events))) = result {
            // A valid external edit can revoke access without restarting Eva.
            // Never reopen an old session if the number reappears in the file.
            if let Some(path) = &bridge.source {
                if let Ok(now) = load(path) {
                    let mut removed = false;
                    for (peer, session) in &peers {
                        if !session.closed() && (now.number != bridge.number || !now.allowed.contains(peer)) {
                            session.close();
                            removed = true;
                        }
                    }
                    if removed && retain_people(&hub.st.db, &now.number, now.allowed.iter().map(String::as_str)).is_err() {
                        *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(NO_STORAGE);
                        return;
                    }
                }
            }
            detail = READY;
            delay = 1;
            for event in &events {
                let Some(msg) = bridge.incoming(event) else {
                    continue;
                };
                if let Some(session) = peers.get(&msg.peer) {
                    let photo = if event["hasMedia"] == true {
                        let Some(dir) = images else { continue };
                        Some(Photo::take(dir,event).ok_or("I could not read this photo. Try sending a JPEG, PNG or WebP under 8 MiB."))
                    } else {
                        None
                    };
                    if transport::receive_with_photo(&hub, session, msg, photo)
                        .await
                        .is_err()
                    {
                        detail = "Could not process an incoming message. Check local storage.";
                    }
                }
            }
            if peers.values().any(|s| s.lock().send_failed) {
                detail = "A reply failed. Check the linked device and send /where to try again.";
            }
        }
        *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(detail);
        tokio::time::sleep(Duration::from_secs(delay)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::HeaderMap, routing::post, Json};

    #[test]
    fn removing_a_linked_number_retires_its_notes_and_chats_but_keeps_replay_protection() {
        let home = tempfile::tempdir().unwrap();
        let st = crate::tests::offline_state(home.path());
        let bridge = Arc::new(Bridge {
            number: "15550120000".into(),
            allowed: vec!["15550120001".into(), "15550120002".into()],
            port: 1,
            token: "x".repeat(32),
            source: None,
        });
        let hub = Hub::new(st, bridge.clone(), 0);
        let peers = bridge.sessions();
        let first = &peers["15550120001"];
        let second = &peers["15550120002"];
        let command = |session: &Arc<Session>, text: &str| {
            let link = session.lock().link.clone();
            conversation::dispatch(&hub, session, &link, text, None)
        };
        for (session, note) in [(first, "tea"), (second, "coffee")] {
            assert!(command(session, "/new").unwrap().contains("#1"));
            assert!(command(session, &format!("/remember {note}")).unwrap().contains("Saved"));
        }
        let db = &hub.st.db;
        let c = db.open_conn().unwrap();
        let id = first.lock().link.id.clone();
        let thread: String = c.query_row("SELECT thread FROM messaging_chats WHERE link=?1", [&id], |r| r.get(0)).unwrap();
        c.execute(
            "INSERT INTO messaging_receipts(link,event,received) VALUES(?1,'event',?2)",
            params![id, Utc::now().timestamp()],
        ).unwrap();
        first.close();
        retain_people(db, &bridge.number, ["15550120002"].into_iter()).unwrap();
        assert!(command(first, "/remember late").is_none());
        let fresh = bridge.sessions();
        let again = &fresh["15550120001"];
        assert!(command(again, "/chats").unwrap().starts_with("No chats"));
        assert!(!command(again, "/switch 1").unwrap().contains("#1"));
        let notes = command(again, "/memory").unwrap();
        assert!(!notes.contains("tea") && !notes.contains("late"));
        assert!(command(second, "/memory").unwrap().contains("coffee"));
        assert!(command(second, "/where").unwrap().contains("#1"));
        assert!(db.get_thread(&thread).unwrap().is_some());
        assert!(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM messaging_receipts WHERE link=?1 AND event='event')",
            [&id], |r| r.get::<_, bool>(0),
        ).unwrap());
        retain_people(db, &bridge.number, std::iter::empty()).unwrap();
        assert!(!command(&fresh["15550120002"], "/memory").unwrap().contains("coffee"));
    }

    #[test]
    fn a_bridge_needs_an_unambiguous_receipt_to_confirm_delivery() {
        for reply in [
            json!({"success":true,"messageId":" "}),
            json!({"success":true,"messageId":"id\nother"}),
            json!({"success":true,"messageId":"id","error":"timeout"}),
            json!({"success":false,"messageId":"id"}),
            json!({"success":true}),
        ] {
            assert!(accepted(&reply).is_err());
        }
        assert!(accepted(&json!({"success":true,"messageId":"sample-1"})).is_ok());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn linked_device_keeps_two_private_senders_separate_and_rejects_other_events() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::tests::offline_state(tmp.path());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let out = sent.clone();
        let event = |number: &str| {
            let jid = format!("{number}@s.whatsapp.net");
            json!({"botIds":["15550120000@s.whatsapp.net"],"senderId":jid,"chatId":jid,
                "readReceiptKey":{"fromMe":false},"messageId":"same","fromOwner":false,
                "isGroup":false,"hasMedia":false,"nativeType":"conversation",
                "timestamp":Utc::now().timestamp(),"body":"/new"})
        };
        let a = event("15550120001");
        let mut image = a.clone();
        let file = tmp.path().join("img_abcdef123456.jpg");
        std::fs::write(&file, b"\xff\xd8\xffdemo").unwrap();
        image["mediaUrls"] = json!([file]);
        assert!(Photo::take(&tmp.path().join("elsewhere"), &image).is_none());
        let photo = Photo::take(tmp.path(), &image).unwrap();
        assert!(!file.exists() && photo.image().mime == "image/jpeg");
        let copied = photo.image().path;
        drop(photo);
        assert!(!copied.exists());
        let mut b = event("15550120002");
        b["chatId"] = json!("12345678@lid");
        let mut events = vec![a.clone(), a.clone(), b, event("15550120003")];
        for (field, bad) in [
            ("botIds", json!([])),
            ("fromOwner", json!(true)),
            ("isGroup", json!(true)),
            ("chatId", json!("123@g.us")),
            ("senderId", json!("123@lid")),
            ("nativeType", json!("videoMessage")),
            ("readReceiptKey", json!({"fromMe":true})),
            ("readReceiptKey", json!({"fromMe":false,"id":"another"})),
        ] {
            let mut item = a.clone();
            item[field] = bad;
            item["messageId"] = json!(field);
            events.push(item);
        }
        let media = Arc::new(Mutex::new(Vec::new()));
        let received = media.clone();
        let app=Router::new()
            .route("/send-media",post(move |Json(v):Json<Value>|async move{
                let bytes = std::fs::read(v["filePath"].as_str().unwrap()).unwrap();
                if v["mediaType"] == "image" {
                    assert_eq!(bytes, b"\x89PNG\r\n\x1a\n");
                    assert_eq!(v["fileName"], "plan.png");
                    assert_eq!(v["caption"], "Plan");
                } else {
                    assert_eq!(v["mediaType"], "document");
                    assert_eq!(bytes, b"%PDF-1.7");
                }
                received.lock().unwrap().push(v["chatId"].as_str().unwrap().to_string());
                Json(json!({"success":true,"messageId":"accepted"}))
            }))
            .route("/auth-proof",get(|h:HeaderMap|async move{
                assert!(h.get("authorization").is_none());
                let key=hmac::Key::new(hmac::HMAC_SHA256,&[b'x';32]);
                let tag=hmac::sign(&key,h["x-hermes-bridge-challenge"].as_bytes());
                Json(json!({"authProof":tag.as_ref().iter().map(|b|format!("{b:02x}")).collect::<String>()}))
            }))
            .route("/health",get(||async{Json(json!({"status":"connected","healthy":true}))}))
            .route("/messages",get(move |h:HeaderMap|async move{
                assert_eq!(h["authorization"],format!("Bearer {}","x".repeat(32)));
                Json(events)
            }))
            .route("/send",post(move |Json(v):Json<Value>|async move{
                out.lock().unwrap().push(v["chatId"].as_str().unwrap().to_string());
                Json(json!({"success":true,"messageId":"ok"}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let file = tmp.path().join("bridge.json");
        let cfg = json!({"port":port,"number":"15550120000","token":"x".repeat(32),
            "allowed":["15550120001","15550120002"]});
        std::fs::write(&file, cfg.to_string()).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(&file).is_err());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut wrong = load(&file).unwrap();
        wrong.token = "z".repeat(32);
        assert!(
            tokio::task::spawn_blocking(move || wrong.request("messages", None))
                .await
                .unwrap()
                .is_err()
        );
        let bridge = Arc::new(load(&file).unwrap());
        let hub = Hub::new(db, bridge.clone(), 0);
        let peers = bridge.sessions();
        let poller = tokio::spawn(poll(
            hub.clone(),
            bridge.clone(),
            peers,
            Default::default(),
            None,
        ));
        tokio::time::timeout(Duration::from_secs(8), async {
            while sent.lock().unwrap().len() < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        poller.abort();
        let restarted = bridge.sessions();
        let c = hub.st.db.open_conn().unwrap();
        for session in restarted.values() {
            let id = session.lock().link.id.clone();
            let counts:(i64,i64)=c.query_row("SELECT (SELECT count(*) FROM messaging_chats WHERE link=?1),(SELECT count(*) FROM messaging_receipts WHERE link=?1)",[id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            assert_eq!(counts, (1, 1));
        }
        let mut replies = sent.lock().unwrap().clone();
        replies.sort();
        assert_eq!(
            replies,
            ["15550120001@s.whatsapp.net", "15550120002@s.whatsapp.net"]
        );
        let stored_bridge = bridge.clone();
        let store = hub.st.db.clone();
        tokio::task::spawn_blocking(move || device::check_delivery(bridge, store))
            .await
            .unwrap();
        replies.insert(0, replies[1].clone());
        replies.push(replies[0].clone());
        assert_eq!(*media.lock().unwrap(), replies);
        let mut removed = cfg;
        removed["allowed"] = json!(["15550120002"]);
        std::fs::write(&file, removed.to_string()).unwrap();
        assert!(stored_bridge.incoming(&a).is_none());
        assert!(stored_bridge.allows("15550120002"));
        server.abort();
    }
}

#[cfg(test)]
mod visual_tests;

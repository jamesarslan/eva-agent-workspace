//! The owner supplies names and numbers, never executable paths. Only the
//! bridge handles the provider session. QR images are returned to the
//! initiating browser on an authenticated POST and never put in a report.
use super::*;
mod ready;
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

#[derive(Clone, Default)]
pub(crate) struct Device(Arc<Mutex<Option<LiveDevice>>>);
struct LiveDevice {
    config: Config,
    revision: String,
    phase: &'static str,
    scan: String,
    qr: Option<String>,
    active: Option<Arc<Bridge>>,
    task: Option<tokio::task::JoinHandle<()>>,
    peers: Vec<Arc<Session>>,
}
impl Drop for LiveDevice {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort()
        }
        for s in &self.peers {
            s.close();
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Contact {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    can_send: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    can_choose_bots: bool,
    name: String,
    number: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    session: String,
    number: String,
    contacts: Vec<Contact>,
}
impl Config {
    fn validate(&self) -> Result<()> {
        if self.session != "session" && !valid_id(&self.session)
            || !api::digits(&self.number, 7, 15)
            || !(1..=CAPACITY).contains(&self.contacts.len())
        {
            return Err(INVALID);
        }
        for (i, c) in self.contacts.iter().enumerate() {
            if !(1..=24).contains(&c.name.len())
                || !c
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !c.name.as_bytes()[0].is_ascii_alphabetic()
                || !api::digits(&c.number, 7, 15)
                || c.number == self.number
                || self.contacts[..i]
                    .iter()
                    .any(|a| a.name.eq_ignore_ascii_case(&c.name) || a.number == c.number)
            {
                return Err(INVALID);
            }
        }
        Ok(())
    }
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn fresh() -> String {
    Uuid::new_v4().simple().to_string()
}
fn path(db: &EvaDb) -> PathBuf {
    db.data_dir().join("whatsapp-device.json")
}
fn save(db: &EvaDb, cfg: &Config) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(db.data_dir()).map_err(|_| NO_STORAGE)?;
    serde_json::to_writer(&mut file, cfg).map_err(|_| NO_STORAGE)?;
    file.as_file().sync_all().map_err(|_| NO_STORAGE)?;
    file.persist(path(db)).map_err(|_| NO_STORAGE)?;
    Ok(())
}
struct Runtime {
    node: PathBuf,
    script: PathBuf,
    root: PathBuf,
}
impl Runtime {
    fn find() -> Option<Self> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        if !home.is_absolute() {
            return None;
        }
        let root = home.join(".local/share/eva-whatsapp");
        let node = [
            home.join(".local/bin/node"),
            "/opt/homebrew/bin/node".into(),
            "/usr/local/bin/node".into(),
            "/usr/bin/node".into(),
        ]
        .into_iter()
        .find(|p| p.is_file())?;
        let script = [
            root.join("bridge/bridge.js"),
            home.join(".hermes/hermes-agent/scripts/whatsapp-bridge/bridge.js"),
        ]
        .into_iter()
        .find(|p| {
            p.is_file()
                && p.with_file_name("node_modules").is_dir()
                && p.with_file_name("bridge_auth.js").is_file()
        })?;
        Some(Self { node, script, root })
    }
}
trait Start: Send + Sync {
    fn launch(
        &self,
        cfg: &Config,
        bridge: &Bridge,
        images: &std::path::Path,
    ) -> Result<tokio::process::Child>;
}
impl Start for Runtime {
    fn launch(
        &self,
        cfg: &Config,
        bridge: &Bridge,
        images: &std::path::Path,
    ) -> Result<tokio::process::Child> {
        let dir = self.root.join(&cfg.session);
        for p in [&self.root, &dir] {
            if p.is_symlink() {
                return Err(INVALID);
            }
            crate::sent_files::private_folder(p).map_err(|_| NO_STORAGE)?;
        }
        Command::new(&self.node)
            .env_clear()
            .current_dir(&dir)
            .arg(&self.script)
            .args([
                "--mode",
                "bot",
                "--pair-json",
                "--port",
                &bridge.port.to_string(),
                "--session",
            ])
            .arg(&dir)
            .env("HOME", &dir)
            .env("HERMES_IMAGE_CACHE_DIR", images)
            .env("WHATSAPP_GROUP_POLICY", "disabled")
            .env("WHATSAPP_DM_POLICY", "allowlist")
            .env("WHATSAPP_ALLOWED_USERS", bridge.allowed.join(","))
            .env("HERMES_WHATSAPP_BRIDGE_TOKEN", &bridge.token)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| OFFLINE)
    }
}

pub(in crate::channels) fn restore(host: &Hub) {
    let file = path(&host.st.db);
    if !file.exists() {
        return;
    }
    let result = (|| {
        use std::os::unix::fs::MetadataExt;
        let info = file.symlink_metadata().map_err(|_| INVALID)?;
        if !info.is_file() || info.nlink() != 1 || info.len() > 8192 || info.mode() & 0o077 != 0 {
            return Err(INVALID);
        }
        let cfg: Config = serde_json::from_slice(&std::fs::read(file).map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
        cfg.validate()?;
        host.st
            .db
            .whatsapp
            .begin(host, cfg, String::new(), Runtime::find().ok_or(OFFLINE)?)
    })();
    if result.is_err() {
        *host.linked.lock().unwrap_or_else(|e| e.into_inner()) = Some(INVALID)
    }
}

impl Device {
    pub(in crate::channels) fn can_choose_bots(&self, link: &Link) -> bool {
        self.lock().as_ref().is_some_and(|d| {
            d.config.number == link.remote_id
                && d.config
                    .contacts
                    .iter()
                    .any(|c| c.number == link.peer && c.can_choose_bots)
        })
    }

    fn lock(&self) -> MutexGuard<'_, Option<LiveDevice>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(in crate::channels) fn report(&self) -> Value {
        if std::env::var_os("EVA_LINKED_WHATSAPP").is_some() {
            return Value::Null;
        }
        let lock = self.lock();
        match lock.as_ref() {
            Some(d) => {
                json!({"state":d.phase,"id":d.revision,"number":d.config.number,"contacts":d.config.contacts})
            }
            None if Runtime::find().is_some() => json!({"state":"available"}),
            None => json!({"state":"missing"}),
        }
    }

    pub(in crate::channels) fn edit(&self, host: &Hub, input: &Value) -> Result<()> {
        if std::env::var_os("EVA_LINKED_WHATSAPP").is_some() || input["confirm"] != true {
            return Err(INVALID);
        }
        let action = input["action"].as_str().ok_or(INVALID)?;
        let mut lock = self.lock();
        let mut cfg = if action == "link_phone" {
            if lock.is_some() || path(&host.st.db).exists() {
                return Err(INVALID);
            }
            Config {
                session: fresh(),
                number: input["number"].as_str().ok_or(INVALID)?.into(),
                contacts: vec![],
            }
        } else {
            let d = lock
                .as_ref()
                .filter(|d| input["id"] == d.revision)
                .ok_or(INVALID)?;
            if action == "unlink_phone" {
                for session in &d.peers {
                    session.close();
                }
                retain_people(&host.st.db, &d.config.number, std::iter::empty())?;
                match std::fs::remove_file(path(&host.st.db)) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(NO_STORAGE),
                    _ => {}
                }
                ready::remove_copies(&host.st.db, &d.config.session);
                *lock = None;
                *host.linked.lock().unwrap_or_else(|e| e.into_inner()) = None;
                return Ok(());
            }
            if action != "phone_senders" || !path(&host.st.db).is_file() {
                return Err(INVALID);
            }
            d.config.clone()
        };
        let key = input["scan"].as_str().unwrap_or_default();
        if action == "link_phone" && !valid_id(key) {
            return Err(INVALID);
        }
        cfg.contacts = serde_json::from_value(input["contacts"].clone()).map_err(|_| INVALID)?;
        cfg.validate()?;
        let runtime = Runtime::find().ok_or(OFFLINE)?;
        if action == "phone_senders" {
            save(&host.st.db, &cfg)?;
        }
        *lock = None;
        drop(lock);
        self.begin(host, cfg, key.to_owned(), runtime)
    }
    pub(in crate::channels) fn code(&self, input: &Value) -> Option<String> {
        let lock = self.lock();
        let d = lock.as_ref()?;
        let scan = input["scan"].as_str()?;
        if d.phase != "pairing"
            || !valid_id(scan)
            || !crate::ct_eq(scan.as_bytes(), d.scan.as_bytes())
        {
            return None;
        }
        d.qr.clone()
    }
    fn begin(
        &self,
        host: &Hub,
        cfg: Config,
        scan: String,
        runtime: impl Start + 'static,
    ) -> Result<()> {
        let mut lock = self.lock();
        if scan.is_empty() {
            retain_people(&host.st.db, &cfg.number, cfg.contacts.iter().map(|c| c.number.as_str()))?;
        }
        let bridge = Arc::new(Bridge {
            source: None,
            number: cfg.number.clone(),
            allowed: cfg.contacts.iter().map(|c| c.number.clone()).collect(),
            token: format!("{}{}", fresh(), fresh()),
            port: std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|l| l.local_addr())
                .map_err(|_| OFFLINE)?
                .port(),
        });
        let peers = bridge.sessions();
        let hub = Hub::new(host.st.clone(), bridge.clone(), 0);
        let status = host.linked.clone();
        let revision = fresh();
        let id = revision.clone();
        let sessions = peers.values().cloned().collect();
        let pairing = !scan.is_empty();
        let config = cfg.clone();
        *status.lock().unwrap_or_else(|e| e.into_inner()) = Some(WAIT);
        let task = tokio::spawn(async move {
            let device = hub.st.db.whatsapp.clone();
            let result = device
                .drive(
                    &id,
                    &config,
                    &runtime,
                    hub,
                    bridge,
                    peers,
                    status.clone(),
                    pairing,
                )
                .await;
            let mut lock = device.lock();
            if let Some(d) = lock.as_mut().filter(|d| d.revision == id) {
                d.active = None;
                d.qr = None;
                d.scan.clear();
                d.phase = "stopped";
                for s in &d.peers {
                    s.close()
                }
                *status.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(result.err().unwrap_or(OFFLINE));
            }
        });
        *lock = Some(LiveDevice {
            config: cfg,
            revision,
            phase: if pairing { "pairing" } else { "starting" },
            scan,
            qr: None,
            active: None,
            task: Some(task),
            peers: sessions,
        });
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive(
        &self,
        id: &str,
        cfg: &Config,
        runtime: &dyn Start,
        hub: Hub,
        bridge: Arc<Bridge>,
        peers: BTreeMap<String, Arc<Session>>,
        status: Status,
        pairing: bool,
    ) -> Result<()> {
        let images = tempfile::tempdir().map_err(|_| NO_STORAGE)?;
        let mut child = runtime.launch(cfg, &bridge, images.path())?;
        let mut lines = BufReader::new(child.stdout.take().ok_or(OFFLINE)?).lines();
        let timeout = tokio::time::sleep(Duration::from_secs(180));
        tokio::pin!(timeout);
        let mut connected = false;
        let mut reader = Box::pin(poll(
            hub.clone(),
            bridge.clone(),
            peers,
            status.clone(),
            Some(images.path()),
        ));
        loop {
            tokio::select! {
                _=&mut timeout,if !connected=>return Err("Pairing timed out. Remove the connection and try again."),
                _=&mut reader,if connected=>return Err(OFFLINE),
                line=lines.next_line()=>{
                    let line=line.map_err(|_|OFFLINE)?.ok_or(OFFLINE)?;
                    let Ok(event)=serde_json::from_str::<Value>(&line) else {continue};
                    match event["event"].as_str(){
                        Some("qr") if pairing&&!connected=>{
                            let qr=event["qr"].as_str().filter(|s|!s.is_empty()&&s.len()<2048).ok_or(INVALID)?;
                            let mut lock=self.lock();
                            let d=lock.as_mut().filter(|d|d.revision==id).ok_or(INVALID)?;
                            d.qr=Some(qr.into());
                        }
                        Some("connected")=>{
                            let who=event["user"]["id"].as_str().and_then(|s|s.strip_suffix("@s.whatsapp.net")).and_then(|s|s.split(':').next());
                            if who!=Some(cfg.number.as_str()){return Err("The phone does not match. Unlink it in WhatsApp and try again.")}
                            let mut lock=self.lock();
                            let d=lock.as_mut().filter(|d|d.revision==id).ok_or(INVALID)?;
                            if pairing && !connected {
                                retain_people(&hub.st.db, &cfg.number, std::iter::empty())?;
                                save(&hub.st.db, cfg)?;
                            }
                            d.qr=None;d.scan.clear();d.phase="paired";d.active=Some(bridge.clone());
                            connected=true;
                        }
                        Some("error"|"qr")=>return Err(OFFLINE),
                        _=>{}
                    }
                }
            }
        }
    }
}

/// Per owner turn. Keep the actual destinations private to the device, and
/// remember attempts even if a later recipient or the bridge fails.
#[derive(Default)]
pub(crate) struct Attempts(BTreeMap<String, Vec<String>>);

/// A single, immutable selection. Never substitute new numbers for an old
/// approval, even when the owner kept a contact's name.
pub(crate) struct Delivery {
    device: Device,
    revision: String,
    contacts: Vec<Contact>,
}
impl Device {
    pub(crate) fn names(&self) -> Vec<String> {
        self.lock()
            .as_ref()
            .filter(|d| d.active.is_some())
            .map(|d| d.config.contacts.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default()
    }
    pub(crate) fn select(&self, names: &[String]) -> Result<Delivery> {
        let lock = self.lock();
        let d = lock
            .as_ref()
            .filter(|d| d.active.is_some())
            .ok_or(OFFLINE)?;
        let contacts: Vec<_> = d
            .config
            .contacts
            .iter()
            .filter(|c| names.contains(&c.name))
            .cloned()
            .collect();
        if contacts.is_empty() || contacts.len() != names.len() {
            return Err("Choose each saved WhatsApp recipient by name once.");
        }
        Ok(Delivery {
            device: self.clone(),
            revision: d.revision.clone(),
            contacts,
        })
    }
}
impl Delivery {
    pub(crate) fn summary(&self) -> String {
        self.contacts
            .iter()
            .map(|c| format!("{} (…{})", c.name, &c.number[c.number.len() - 4..]))
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub(crate) fn claim(&self, attempts: &mut Attempts, hash: &str) -> bool {
        let peers = attempts.0.entry(hash.to_owned()).or_default();
        if self.contacts.iter().any(|c| peers.contains(&c.number)) {
            return false;
        }
        peers.extend(self.contacts.iter().map(|c| c.number.clone()));
        true
    }
    pub(crate) fn send(
        self,
        name: &str,
        bytes: &[u8],
        caption: Option<&str>,
        current: &dyn Fn() -> bool,
    ) -> Result<String> {
        self.deliver(name, Media::new("application/pdf", bytes)?, caption, current)
    }
    pub(crate) fn send_png(
        self,
        name: &str,
        bytes: &[u8],
        caption: Option<&str>,
        current: &dyn Fn() -> bool,
    ) -> Result<String> {
        if !name.to_ascii_lowercase().ends_with(".png")
            || name
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
            || caption.is_some_and(|s| s.encode_utf16().count() > visual::MAX_CAPTION)
        {
            return Err("Choose a PNG file and a caption up to 1,024 characters.");
        }
        self.deliver(name, Media::new("image/png", bytes)?, caption, current)
    }
    fn deliver(
        self,
        name: &str,
        media: Media,
        caption: Option<&str>,
        current: &dyn Fn() -> bool,
    ) -> Result<String> {
        let mut accepted = Vec::new();
        for c in self.contacts {
            let bridge = self
                .device
                .lock()
                .as_ref()
                .filter(|d| d.revision == self.revision)
                .and_then(|d| d.active.clone());
            if !current() || bridge.is_none_or(|b| {
                media
                    .send(&b, &c.number, name, caption, &|| {
                        current() && self.device
                            .lock()
                            .as_ref()
                            .is_some_and(|d| d.revision == self.revision && d.active.is_some())
                    })
                    .is_err()
            }) {
                return Err("Stopped. Delivery is uncertain or the sender list changed. Check WhatsApp before trying again. Do not retry automatically.");
            }
            accepted.push(c.name);
        }
        Ok(accepted.join(", "))
    }
}

#[cfg(test)]
impl Device {
    pub(crate) fn fake_contact_for_test(&self) {
        self.fake_contacts(Arc::new(Bridge {
            source: None,
            number: "15550120000".into(),
            allowed: vec!["15550120001".into()],
            port: 1,
            token: "x".repeat(32),
        }));
    }

    fn fake_contacts(&self, bridge: Arc<Bridge>) {
        let config = Config {
            number: bridge.number.clone(),
            session: fresh(),
            contacts: bridge
                .allowed
                .iter()
                .enumerate()
                .map(|(i, n)| Contact {
                    name: if bridge.allowed.len() == 1 {
                        "Peer".into()
                    } else {
                        format!("Peer{i}")
                    },
                    can_send: i == 0,
                    can_choose_bots: false,
                    number: n.clone(),
                })
                .collect(),
        };
        config.validate().unwrap();
        *self.lock() = Some(LiveDevice {
            config,
            revision: fresh(),
            phase: "paired",
            scan: String::new(),
            qr: None,
            active: Some(bridge),
            task: None,
            peers: vec![],
        });
    }
}

#[cfg(test)]
#[test]
fn owner_delivery_retries_cannot_repeat_a_recipient_and_stale_senders_cannot_list_pdfs() {
    let home = tempfile::tempdir().unwrap();
    let db = crate::tests::offline_state(home.path()).db;
    let bridge = Arc::new(Bridge {
        number: "15550120000".into(),
        allowed: vec!["15550120001".into(), "15550120002".into()],
        port: 1,
        token: "x".repeat(32),
        source: None,
    });
    let peers = bridge.sessions();
    let device = Device::default();
    device.fake_contacts(bridge);
    let mut attempts = Attempts::default();
    let first = device.select(&["Peer0".into()]).unwrap();
    assert!(first.claim(&mut attempts, "document"));
    assert!(first.send("plan.pdf", b"%PDF-1.7", None, &|| false).is_err());
    let both = device.select(&["Peer1".into(), "Peer0".into()]).unwrap();
    assert!(!both.claim(&mut attempts, "document"));
    let other = device.select(&["Peer1".into()]).unwrap();
    assert!(other.claim(&mut attempts, "document"));
    assert!(both.claim(&mut attempts, "different"));
    device.prepare(&db, "Private plan").unwrap().save(b"%PDF-1.7").unwrap();
    let session = &peers["15550120001"];
    let sender = session.lock().link.clone();
    let list = || device.ready_request(&db, &sender, "/pdfs", &|| !session.closed()).unwrap();
    assert!(list().unwrap().contains("private plan"));
    session.close();
    assert!(list().is_err());
}

#[cfg(test)]
pub(super) fn check_delivery(bridge: Arc<Bridge>, db: EvaDb) {
    let peers = bridge.sessions();
    let device = Device::default();
    device.fake_contacts(bridge);
    assert!(device.select(&["Unknown".into()]).is_err());
    assert!(device.select(&["Peer1".into(), "Peer1".into()]).is_err());
    let owner = peers["15550120001"].lock().link.clone();
    let guest = peers["15550120002"].lock().link.clone();
    device
        .prepare(&db, "Travel guide")
        .unwrap()
        .save(b"%PDF-1.7")
        .unwrap();
    let ask = |link: &Link, text: &str| device.ready_request(&db, link, text, &|| true);
    assert!(ask(&guest, "/pdfs").unwrap().is_err());
    assert!(ask(&guest, "Send travel guide to me").is_none());
    assert!(ask(&owner, "Send travel guide to me").is_some());
    assert!(ask(&owner, "Send a new PDF to me").is_none());
    assert!(ask(&guest, "Send travel guide to Peer0").unwrap().is_err());
    assert!(ask(&owner, "Send travel guide to +15550120004").unwrap().is_err());
    assert!(ask(&owner, "Send ../travel guide to Peer1").unwrap().is_err());
    assert!(ask(&owner, "/pdfs").unwrap().unwrap().contains("travel guide"));
    assert!(ask(&owner, "Send travel guide to +1 555 012 0002").unwrap().unwrap().contains("Peer1"));
    let saved = device.select(&device.names()).unwrap();
    let again = device.select(&device.names()).unwrap();
    assert_eq!(
        saved.send("demo.pdf", b"%PDF-1.7", None, &|| true).unwrap(),
        "Peer0, Peer1"
    );
    let image = device.select(&["Peer1".into()]).unwrap();
    assert_eq!(
        image
            .send_png("plan.png", b"\x89PNG\r\n\x1a\n", Some("Plan"), &|| true)
            .unwrap(),
        "Peer1"
    );
    device.lock().as_mut().unwrap().revision = fresh();
    assert!(again.send("demo.pdf", b"%PDF-1.7", None, &|| true).is_err());
}

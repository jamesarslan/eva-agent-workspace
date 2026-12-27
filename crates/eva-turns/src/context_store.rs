//! What Eva knows about context windows between turns: limits learned from refused requests,
//! kept in memory with optional persistence, and a way to ask a server on this computer. The same
//! question to that server also brings the effort levels it takes.

use std::collections::BTreeMap;
use std::fmt::Debug;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

static ATOMIC_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

use eva_endpoints::{Thinking, ToolTrouble};
use eva_harness::{HarnessEvent, EMPTY_LENGTH_STOP};
use eva_router::{Lane, LaneKind};

use crate::facts::thinking_at_service;
use crate::window::SMALLEST;

/// File name written inside the caller-supplied directory when persistence is enabled.
pub const CONTEXT_WINDOWS_FILENAME: &str = "lane-context-windows.json";

/// Turns that run at the same time each open the file, and every one writes all of it.
static WRITING: Mutex<()> = Mutex::new(());

/// Asks a model server about a model. A trait so that tests need no server.
pub trait WindowProbe: Send + Sync + Debug {
    /// How much it has loaded now.
    fn loaded(&self, address: &str, model: &str) -> Option<usize>;

    /// Why the tools of `model` will not work there, when the server said so when it was last asked.
    fn tool_trouble(&self, _address: &str, _model: &str) -> Option<ToolTrouble> {
        None
    }

    /// Which effort levels it takes, as it said when it was last asked.
    fn thinking(&self, _address: &str, _model: &str) -> Thinking {
        Thinking::Unknown
    }

    /// How much a server that needs a key has loaded.
    fn loaded_with_key(&self, _address: &str, _key: &str, _model: &str) -> Option<usize> {
        None
    }
}

/// Servers on this computer. Other addresses are not asked, and one that needs a key only how much
/// it has loaded.
#[derive(Debug)]
struct LocalServers;

/// What each address said last about a model. A server that is busy, or has put the model away for
/// now, says nothing, and a long chat must not lose its text because of that.
static SAID: Mutex<BTreeMap<(String, String), Said>> = Mutex::new(BTreeMap::new());

#[derive(Debug, Clone, Default)]
struct Said {
    window: Option<usize>,
    thinking: Thinking,
    trouble: Option<ToolTrouble>,
}

fn said() -> MutexGuard<'static, BTreeMap<(String, String), Said>> {
    SAID.lock().unwrap_or_else(|e| e.into_inner())
}

/// The effort levels the server at `address` takes for `model`, as far as it said so before. Asks
/// nothing, so a list of models can use it. A secure address can be a service with a list.
pub fn known_thinking(address: &str, model: &str) -> Thinking {
    let norm = without_secrets(address);
    let known = {
        let said = said();
        said.get(&(norm.clone(), model.to_string()))
            .or_else(|| {
                if !model.is_empty() {
                    return None;
                }
                let mut at_addr = said.iter().filter(|((addr, _), entry)| addr == &norm && entry.thinking != Thinking::Unknown);
                let first = at_addr.next()?;
                at_addr.next().is_none().then_some(first.1)
            })
            .map(|last| last.thinking.clone())
            .unwrap_or_default()
    };
    if known == Thinking::Unknown && address.starts_with("https://") {
        return thinking_at_service(address, model).unwrap_or_default();
    }
    known
}

/// Ask the server at `address` what it says about `model` now, and remember it. Only a server on
/// this computer that needs no key is asked, without a prompt.
pub fn ask_server(address: &str, model: &str) {
    let now = eva_endpoints::loaded_model(address, model).unwrap_or_default();
    if let Some(places) = now.places {
        eva_harness::set_places(address, model, places);
    }
    let mut said = said();
    let last = said.entry((without_secrets(address), model.to_string())).or_default();
    last.window = now.window.and_then(|n| usize::try_from(n).ok()).or(last.window);
    last.trouble = now.trouble;
    if now.thinking != Thinking::Unknown {
        last.thinking = now.thinking;
    }
}

impl WindowProbe for LocalServers {
    fn loaded(&self, address: &str, model: &str) -> Option<usize> {
        ask_server(address, model);
        said().get(&(without_secrets(address), model.to_string()))?.window
    }

    fn loaded_with_key(&self, address: &str, key: &str, model: &str) -> Option<usize> {
        let now = eva_endpoints::loaded_window_with_key(address, key, model, &eva_endpoints::UreqTransport);
        let mut said = said();
        let last = said.entry((without_secrets(address), model.to_string())).or_default();
        last.window = now.and_then(|n| usize::try_from(n).ok()).or(last.window);
        last.window
    }

    fn thinking(&self, address: &str, model: &str) -> Thinking {
        known_thinking(address, model)
    }

    fn tool_trouble(&self, address: &str, model: &str) -> Option<ToolTrouble> {
        said().get(&(without_secrets(address), model.to_string()))?.trouble.clone()
    }
}

/// What a learned limit belongs to: a model on a lane at an address, and the setting that was
/// tried, so that a new setting gets a fresh start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place(String);

impl Place {
    /// `elsewhere` is the address of a Vertex lane that does not go to Google directly.
    pub fn new(lane: &Lane, elsewhere: Option<&str>, model: &str, setting: Option<usize>) -> Self {
        let address = match (&lane.kind, elsewhere) {
            (LaneKind::Vertex { location, .. }, None) => format!("vertex/{}", location.trim()),
            (LaneKind::Vertex { .. }, Some(url)) => without_secrets(url),
            _ => Some(without_secrets(lane.kind.service_url())).filter(|url| !is_relay(url)).unwrap_or_default(),
        };
        let mut parts = vec![lane.id.clone(), model.to_string(), address];
        parts.extend(setting.map(|size| format!("set to {size}")));
        // An older Eva wrote the lane alone as the key. A list cannot be mistaken for one, and
        // that older Eva still reads the file.
        Self(serde_json::Value::from(parts).to_string())
    }
}

/// An address without sign-in, query, last slash or the `/v1` that not every lane writes out.
pub(crate) fn without_secrets(url: &str) -> String {
    let url = url.trim().split(['?', '#']).next().unwrap_or_default().trim_end_matches('/');
    let url = url.strip_suffix("/v1").unwrap_or(url);
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_string() };
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.rsplit('@').next().unwrap_or_default();
    format!("{scheme}://{host}{path}")
}

/// Whether an address without secrets is Eva's own relay to a hosted service: on this computer, with
/// 32 random bytes in Base64 as its path. The port and the path are new every time and say nothing
/// about that service, so the lane and the model have to do.
pub(crate) fn is_relay(url: &str) -> bool {
    let Some((host, path)) = url.strip_prefix("http://").and_then(|rest| rest.split_once('/')) else { return false };
    host.starts_with("127.0.0.1:")
        && path.len() == 43
        && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// Stores learned context window limits in tokens.
///
/// Kept in memory and optionally persisted to a small JSON file so learned limits
/// survive restarts.
#[derive(Debug)]
pub struct ContextWindowStore {
    path: Option<PathBuf>,
    windows: Mutex<BTreeMap<String, usize>>,
    probe: Option<Arc<dyn WindowProbe>>,
}

impl Default for ContextWindowStore {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl ContextWindowStore {
    /// Create an in-memory store that does not read or write disk and asks no server.
    pub fn in_memory() -> Self {
        Self {
            path: None,
            windows: Mutex::new(BTreeMap::new()),
            probe: None,
        }
    }

    /// Open a persistent store backed by `<dir>/lane-context-windows.json`. It asks no server.
    ///
    /// If the file does not exist yet, starts empty and creates it on the first [`Self::record`].
    pub fn open(dir: impl AsRef<Path>) -> io::Result<Self> {
        let path = dir.as_ref().join(CONTEXT_WINDOWS_FILENAME);
        let windows = Mutex::new(read(&path)?);
        Ok(Self { path: Some(path), windows, probe: None })
    }

    /// The store for real turns: what was learned before, from `dir`, and what a model server on
    /// this computer says now. A file that cannot be read does not stop a turn.
    pub fn for_turns(dir: impl AsRef<Path>) -> Self {
        Self::open(dir).unwrap_or_default().with_probe(Arc::new(LocalServers))
    }

    /// Ask `probe` which window a server has loaded.
    pub fn with_probe(mut self, probe: Arc<dyn WindowProbe>) -> Self {
        self.probe = Some(probe);
        self
    }

    /// Path to the backing JSON file, when persistence is enabled.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn windows(&self) -> MutexGuard<'_, BTreeMap<String, usize>> {
        self.windows.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The window the server at `address` has loaded for `model` now.
    pub(crate) fn ask(&self, address: &str, model: &str) -> Option<usize> {
        self.probe.as_ref()?.loaded(address, model)
    }

    /// The same of a server that needs `key`.
    pub(crate) fn ask_with_key(&self, address: &str, key: &str, model: &str) -> Option<usize> {
        self.probe.as_ref()?.loaded_with_key(address, key, model)
    }

    /// Why the tools of `model` will not work on the server at `address`, if it says so.
    pub(crate) fn tool_trouble(&self, address: &str, model: &str) -> Option<ToolTrouble> {
        self.probe.as_ref()?.tool_trouble(address, model)
    }

    /// The effort levels the server at `address` takes for `model`, as it said in [`Self::ask`].
    pub(crate) fn thinking(&self, address: &str, model: &str) -> Thinking {
        self.probe.as_ref().map(|probe| probe.thinking(address, model)).unwrap_or_default()
    }

    /// The limit learned at `place`, if any.
    pub fn learned(&self, place: &Place) -> Option<usize> {
        self.windows().get(&place.0).copied()
    }

    /// A limit that an older Eva saved under the lane alone.
    pub fn learned_by_lane(&self, lane_id: &str) -> Option<usize> {
        self.windows().get(lane_id).map(|&tokens| tokens.max(SMALLEST))
    }

    /// Return a snapshot of all recorded context windows.
    pub fn snapshot(&self) -> BTreeMap<String, usize> {
        self.windows().clone()
    }

    /// Record a learned context window size for `place` and persist if configured.
    pub fn record(&self, place: &Place, window_tokens: usize) -> io::Result<()> {
        let mut windows = self.windows();
        if let Some(path) = &self.path {
            let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
            // Keep what another turn learned since this one started.
            windows.extend(read(path).unwrap_or_default());
            windows.insert(place.0.clone(), window_tokens);
            return write_atomic_json(path, &*windows);
        }
        windows.insert(place.0.clone(), window_tokens);
        Ok(())
    }

    /// Remember a limit that `event` says was found at `place`.
    ///
    /// An answer that ended empty at its length limit is no proof: a model that thinks out of
    /// sight ends the same way. That limit holds for the turn and is not saved.
    ///
    /// A server can refuse a short prompt because of the long answer asked for. The turn then goes
    /// on with very little text, but later turns must not be held to that.
    pub fn learn(&self, place: &Place, event: &HarnessEvent) -> io::Result<()> {
        match event {
            HarnessEvent::ContextWindowLowered { new_window, reason, .. } if reason != EMPTY_LENGTH_STOP => {
                self.record(place, (*new_window).max(SMALLEST))
            }
            _ => Ok(()),
        }
    }
}

fn read(path: &Path) -> io::Result<BTreeMap<String, usize>> {
    match fs::read_to_string(path) {
        Ok(raw) if raw.trim().is_empty() => Ok(BTreeMap::new()),
        Ok(raw) => serde_json::from_str(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

/// Write all of `data`, or leave the file as it was.
pub(crate) fn write_atomic_json(path: &Path, data: &impl serde::Serialize) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(data)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let seq = ATOMIC_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".{}.{}.{seq}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("eva"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);

    {
        let mut file = File::create(&tmp_path)?;
        file.write_all(json.as_bytes())?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }

    fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(address: &str) -> Lane {
        Lane {
            id: "local".into(),
            label: "Local".into(),
            enabled: true,
            kind: LaneKind::OpenAi {
                base_url: address.into(),
                model: "coder".into(),
                api_key: String::new(),
                service: String::new(),
            },
            limits: Default::default(),
            purposes: Vec::new(),
            read_only: false,
        }
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            Self(std::env::temp_dir().join(format!("eva-store-{name}-{}", std::process::id())))
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_file_from_an_older_eva_loads_and_stays_readable_for_it() {
        let dir = TempDir::new("old");
        fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join(CONTEXT_WINDOWS_FILENAME);
        fs::write(&file, r#"{"local": 4096}"#).unwrap();
        let store = ContextWindowStore::open(&dir.0).unwrap();
        let place = Place::new(&lane("http://127.0.0.1:8080"), None, "coder", None);
        assert_eq!((store.learned(&place), store.learned_by_lane("local")), (None, Some(4_096)));

        store.record(&place, 12_000).unwrap();
        // An older Eva reads one number for each name.
        let old: BTreeMap<String, usize> = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(old["local"], 4_096);
        assert_eq!(ContextWindowStore::open(&dir.0).unwrap().learned(&place), Some(12_000));
    }

    #[test]
    fn a_refused_short_prompt_does_not_leave_a_uselessly_small_limit() {
        let store = ContextWindowStore::in_memory();
        let place = Place::new(&lane("http://127.0.0.1:8080"), None, "coder", None);
        for (new_window, saved) in [(359, 2_048), (6_000, 6_000)] {
            let reason = "server returned HTTP 400 indicating context limit exceeded".into();
            let event = HarnessEvent::ContextWindowLowered { previous_window: 8_192, new_window, reason };
            store.learn(&place, &event).unwrap();
            assert_eq!(store.learned(&place), Some(saved));
        }
    }

    #[test]
    fn turns_at_the_same_time_keep_what_the_others_learned() {
        let dir = TempDir::new("together");
        let place = |port: usize| Place::new(&lane(&format!("http://127.0.0.1:{port}")), None, "coder", None);
        let stores: Vec<_> = (0..8).map(|_| ContextWindowStore::open(&dir.0).unwrap()).collect();
        std::thread::scope(|turns| {
            for (n, store) in stores.iter().enumerate() {
                turns.spawn(move || store.record(&place(n), 4_096 + n).unwrap());
            }
        });
        assert_eq!(ContextWindowStore::open(&dir.0).unwrap().snapshot().len(), 8);
    }

    #[test]
    fn an_address_is_kept_without_its_secrets() {
        let place = |address: &str| Place::new(&lane(address), None, "coder", None);
        assert_eq!(place("http://name:secret@127.0.0.1:8080/v1/?key=secret"), place("http://127.0.0.1:8080"));
        assert_eq!(place("http://127.0.0.1:8080/v1").0, r#"["local","coder","http://127.0.0.1:8080"]"#);
        assert_eq!(place("https://example.com/a@b").0, r#"["local","coder","https://example.com/a@b"]"#);
    }

    #[test]
    fn a_limit_found_through_evas_relay_is_found_again_and_its_one_time_address_is_not_saved() {
        let relay = |port: u16, path: char| {
            let address = format!("http://127.0.0.1:{port}/{}/v1", path.to_string().repeat(43));
            Place::new(&lane(&address), None, "coder", None)
        };
        assert_eq!(relay(50_000, 'a'), relay(50_001, 'b'));
        assert_eq!(relay(50_000, 'a').0, r#"["local","coder",""]"#);
        // A person's own proxy keeps its address.
        let own = Place::new(&lane("http://127.0.0.1:4000/openai"), None, "coder", None);
        assert_eq!(own.0, r#"["local","coder","http://127.0.0.1:4000/openai"]"#);
    }

    #[test]
    fn known_thinking_matches_normalized_addresses_and_single_model_lanes() {
        let levels = Thinking::Levels(vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()]);
        said().insert((without_secrets("http://127.0.0.1:19991/v1"), "demo-model".into()), Said { window: Some(65_536), thinking: levels.clone(), ..Said::default() });
        assert_eq!(known_thinking("http://127.0.0.1:19991", "demo-model"), levels);
        assert_eq!(known_thinking("http://127.0.0.1:19991/v1/", "demo-model"), levels);
        assert_eq!(known_thinking("http://127.0.0.1:19991/v1", ""), levels);
        assert_eq!(known_thinking("http://127.0.0.1:19991/v1", "other-model"), Thinking::Unknown);
    }
}

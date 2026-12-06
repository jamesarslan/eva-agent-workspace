use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use eva_catalog::{
    download_entry_with, fetch, hub_revision_with, same_file, Backend, CancelToken, CatalogEntry,
    CatalogFile, CatalogMemoryModel, CatalogSettings, DiskSpace, DownloadError, DownloadOptions,
    DownloadPhase, DownloadRegistry, FetchOptions, FileRole, HttpClient, HttpError, HttpStream,
    HubFileInfo, HubToken, KvPrecision, Status, ToolCalling, UreqHttpClient,
};
use ring::digest::{digest, SHA256};

const REV: &str = "1111111111111111111111111111111111111111";
const TEST_SECRET: &str = "unit-test-bearer-secret-value";

fn sha256_hex(data: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let d = digest(&SHA256, data);
    let mut out = String::with_capacity(64);
    for &b in d.as_ref() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn sample_data() -> Vec<u8> {
    let mut data = Vec::with_capacity(256 * 41 + 4);
    for _ in 0..41 {
        data.extend(0u8..=255u8);
    }
    data.extend_from_slice(b"tail");
    data
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "eva-catalog-{prefix}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct FixedDiskSpace(u64);

impl DiskSpace for FixedDiskSpace {
    fn free_bytes(&self, _folder: &Path) -> io::Result<u64> {
        Ok(self.0)
    }
}

#[derive(Clone, Debug)]
struct RecordedRequest {
    path: String,
    headers: BTreeMap<String, String>,
}

enum ServerAction {
    Serve {
        body: Vec<u8>,
        honour_range: bool,
        drop_after: Option<usize>,
    },
    Status {
        code: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    },
}

/// Canned loopback HTTP/1.1 server for testing real `UreqHttpClient` requests without touching
/// any remote host.
struct LoopbackServer {
    base_url: String,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl LoopbackServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&RecordedRequest, usize) -> ServerAction + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        listener
            .set_nonblocking(true)
            .expect("set nonblocking");

        let requests = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let reqs_clone = Arc::clone(&requests);
        let shut_clone = Arc::clone(&shutdown);
        let handler = Arc::new(handler);

        let handle = thread::spawn(move || {
            let mut count = 0usize;
            while !shut_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                            continue;
                        }
                        let path = request_line
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or("/")
                            .to_string();
                        let mut headers = BTreeMap::new();
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                break;
                            }
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if trimmed.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = trimmed.split_once(':') {
                                headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                            }
                        }

                        let rec = RecordedRequest { path, headers };
                        reqs_clone.lock().unwrap().push(rec.clone());
                        let action = handler(&rec, count);
                        count += 1;

                        match action {
                            ServerAction::Serve {
                                body,
                                honour_range,
                                drop_after,
                            } => {
                                let start = if honour_range {
                                    rec.headers
                                        .get("range")
                                        .and_then(|v| v.strip_prefix("bytes="))
                                        .and_then(|v| v.strip_suffix('-'))
                                        .and_then(|v| v.parse::<usize>().ok())
                                } else {
                                    None
                                };
                                if let Some(offset) = start {
                                    if offset >= body.len() {
                                        let _ = write!(
                                            stream,
                                            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                        );
                                        continue;
                                    }
                                    let slice = &body[offset..];
                                    let end = body.len() - 1;
                                    let total = body.len();
                                    let _ = write!(
                                        stream,
                                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {offset}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        slice.len()
                                    );
                                    let to_write = drop_after
                                        .map(|n| n.min(slice.len()))
                                        .unwrap_or(slice.len());
                                    let _ = stream.write_all(&slice[..to_write]);
                                } else {
                                    let _ = write!(
                                        stream,
                                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                        body.len()
                                    );
                                    let to_write = drop_after
                                        .map(|n| n.min(body.len()))
                                        .unwrap_or(body.len());
                                    let _ = stream.write_all(&body[..to_write]);
                                }
                                let _ = stream.flush();
                            }
                            ServerAction::Status {
                                code,
                                body,
                                headers: extra,
                            } => {
                                let _ = write!(stream, "HTTP/1.1 {code} Status\r\n");
                                for (k, v) in extra {
                                    let _ = write!(stream, "{k}: {v}\r\n");
                                }
                                let _ = write!(
                                    stream,
                                    "Content-Length: {}\r\nConnection: close\r\n\r\n",
                                    body.len()
                                );
                                let _ = stream.write_all(&body);
                                let _ = stream.flush();
                            }
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            requests,
            shutdown,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct OfflineClient {
    calls: AtomicUsize,
}

impl OfflineClient {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl HttpClient for OfflineClient {
    fn get(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(HttpError::Transport {
            message: "connection refused".to_string(),
        })
    }
}

struct Gate {
    lock: Mutex<bool>,
    cv: Condvar,
}

impl Gate {
    fn new() -> Self {
        Self {
            lock: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn open(&self) {
        let mut opened = self.lock.lock().unwrap();
        *opened = true;
        self.cv.notify_all();
    }

    fn wait(&self, timeout: Duration) -> bool {
        let guard = self.lock.lock().unwrap();
        let (guard, _) = self
            .cv
            .wait_timeout_while(guard, timeout, |opened| !*opened)
            .unwrap();
        *guard
    }
}

struct GatedReader {
    data: Vec<u8>,
    pos: usize,
    first_chunk: usize,
    reached: Arc<Gate>,
    release: Arc<Gate>,
    stalled_once: bool,
}

impl Read for GatedReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.data.len() {
            return Ok(0);
        }
        if !self.stalled_once {
            let n = self.first_chunk.min(buf.len()).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            self.stalled_once = true;
            return Ok(n);
        }
        self.reached.open();
        self.release.wait(Duration::from_secs(5));
        let n = buf.len().min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct GatedClient {
    by_url: BTreeMap<String, Vec<u8>>,
    reached: Arc<Gate>,
    release: Arc<Gate>,
}

impl HttpClient for GatedClient {
    fn get(
        &self,
        url: &str,
        _headers: &[(String, String)],
        _timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        let body = self.by_url.get(url).cloned().unwrap_or_default();
        Ok(HttpStream {
            status: 200,
            headers: BTreeMap::new(),
            body: Box::new(GatedReader {
                data: body,
                pos: 0,
                first_chunk: 1000,
                reached: Arc::clone(&self.reached),
                release: Arc::clone(&self.release),
                stalled_once: false,
            }),
        })
    }
}

struct CountingClient {
    calls: AtomicUsize,
    by_url: BTreeMap<String, Vec<u8>>,
}

impl CountingClient {
    fn new(by_url: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            by_url,
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl HttpClient for CountingClient {
    fn get(
        &self,
        url: &str,
        _headers: &[(String, String)],
        _timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let body = self.by_url.get(url).cloned().unwrap_or_default();
        Ok(HttpStream {
            status: 200,
            headers: BTreeMap::new(),
            body: Box::new(Cursor::new(body)),
        })
    }
}

fn sample_entry(weights: &[u8], template: &[u8]) -> CatalogEntry {
    CatalogEntry {
        id: "alpha-q8".to_string(),
        model: "alpha-q4".to_string(),
        label: "Alpha Q4".to_string(),
        repo: "org/Alpha-GGUF".to_string(),
        revision: REV.to_string(),
        engine: "llama.cpp".to_string(),
        licence: "Apache-2.0".to_string(),
        licence_note: String::new(),
        backends: vec![Backend::Cuda],
        min_memory_gib: 8.0,
        rank: 1,
        status: Status::Suggested,
        tool_calling: ToolCalling::Ok,
        why: "A fixture pick.".to_string(),
        settings: CatalogSettings {
            engine: "llama.cpp".to_string(),
            kv: "auto".to_string(),
            draft: false,
            lora: false,
            vision: false,
            context: 32768,
            thinking: None,
            engine_args: Some(vec!["--cache-type-k".to_string(), "q8_0".to_string()]),
        },
        kv: KvPrecision::Q8_0,
        extras: Vec::new(),
        files: vec![
            CatalogFile {
                repo: "org/Alpha-GGUF".to_string(),
                revision: REV.to_string(),
                path: "sub/Alpha-Q4.gguf".to_string(),
                name: "sub/Alpha-Q4.gguf".to_string(),
                bytes: weights.len() as u64,
                sha256: Some(sha256_hex(weights)),
                role: FileRole::Weights,
            },
            CatalogFile {
                repo: "org/Alpha-GGUF".to_string(),
                revision: REV.to_string(),
                path: "chat_template.jinja".to_string(),
                name: "chat_template.jinja".to_string(),
                bytes: template.len() as u64,
                sha256: None,
                role: FileRole::Companion,
            },
        ],
        download_bytes: (weights.len() + template.len()) as u64,
        resident_bytes: weights.len() as u64,
        lora_bytes: 0,
        memory_model: CatalogMemoryModel::Tier,
        drafter: Vec::new(),
        evidence: None,
        measured_on: None,
    }
}

#[test]
fn fetch_downloads_and_verifies_over_loopback() {
    let tmp = TempDir::new("clean");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();
    let server = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: None,
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let client = UreqHttpClient::new();
    let mut phases = Vec::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        chunk_bytes: 1000,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };

    let result = fetch(&server.url("/file.gguf"), &dest, &opts, &client, |phase, done| {
        phases.push((phase, done));
    })
    .expect("clean download succeeds");

    assert_eq!(result, dest);
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert!(!part.exists());
    assert_eq!(server.recorded().len(), 1);
    assert!(!server.recorded()[0].headers.contains_key("range"));
    assert_eq!(phases.first().unwrap().0, DownloadPhase::Downloading);
    assert_eq!(phases.last(), Some(&(DownloadPhase::Downloading, data.len() as u64)));
}

#[test]
fn fetch_resumes_after_drop() {
    let tmp = TempDir::new("resume-drop");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();
    let server = LoopbackServer::start(move |_, call_idx| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: if call_idx == 0 { Some(3000) } else { None },
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        chunk_bytes: 1000,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };

    fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).expect("resume succeeds");
    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    assert!(!reqs[0].headers.contains_key("range"));
    assert_eq!(reqs[1].headers.get("range").map(String::as_str), Some("bytes=3000-"));
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert!(!part.exists());
}

#[test]
fn fetch_cancel_keeps_part_then_resumes() {
    let tmp = TempDir::new("cancel-resume");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();
    let server = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: None,
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let client = UreqHttpClient::new();
    let token = CancelToken::new();
    let cancel_handle = token.clone();

    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        cancel: Some(token),
        chunk_bytes: 1000,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };

    let err = fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, done| {
        if done >= 4000 {
            cancel_handle.cancel();
        }
    })
    .unwrap_err();

    assert_eq!(err, DownloadError::Cancelled);
    assert_eq!(
        err.to_string(),
        "Download cancelled. Start it again to resume where it stopped."
    );
    let part_len = fs::metadata(&part).unwrap().len();
    assert!(part_len >= 4000 && part_len < data.len() as u64);
    assert!(!dest.exists());

    let mut phases = Vec::new();
    let resume_opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        chunk_bytes: 1000,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };
    fetch(&server.url("/file.gguf"), &dest, &resume_opts, &client, |phase, _| {
        phases.push(phase);
    })
    .expect("resume after cancel succeeds");

    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    assert_eq!(
        reqs[1].headers.get("range").map(String::as_str),
        Some(format!("bytes={part_len}-").as_str())
    );
    assert_eq!(phases.first(), Some(&DownloadPhase::Checking));
    assert_eq!(phases.last(), Some(&DownloadPhase::Downloading));
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert!(!part.exists());
}

#[test]
fn fetch_stops_before_asking_when_already_cancelled() {
    let tmp = TempDir::new("pre-cancelled");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let client = OfflineClient::new();
    let token = CancelToken::new();
    token.cancel();

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        cancel: Some(token),
        chunk_bytes: 1000,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };

    assert_eq!(
        fetch("http://127.0.0.1:9/file.gguf", &dest, &opts, &client, |_, _| {}).unwrap_err(),
        DownloadError::Cancelled
    );
    assert_eq!(client.calls(), 0);

    fs::write(&part, &data[..2500]).unwrap();
    assert_eq!(
        fetch("http://127.0.0.1:9/file.gguf", &dest, &opts, &client, |_, _| {}).unwrap_err(),
        DownloadError::Cancelled
    );
    assert_eq!(fs::metadata(&part).unwrap().len(), 2500);
    assert_eq!(client.calls(), 0);
}

#[test]
fn fetch_restarts_when_range_ignored() {
    let tmp = TempDir::new("range-ignored");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();
    let server = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: false,
        drop_after: None,
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    fs::write(&part, vec![b'x'; 2000]).unwrap();

    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        chunk_bytes: 1000,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };
    fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).expect("restart succeeds");
    assert_eq!(
        server.recorded()[0].headers.get("range").map(String::as_str),
        Some("bytes=2000-")
    );
    assert_eq!(fs::read(&dest).unwrap(), data);
}

#[test]
fn fetch_checksum_mismatch_removes_part() {
    let tmp = TempDir::new("bad-sha");
    let data = sample_data();
    let served = data.clone();
    let server = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: None,
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let bad_sha = "0".repeat(64);
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&bad_sha),
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };

    let err = fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).unwrap_err();
    assert_eq!(
        err,
        DownloadError::ChecksumMismatch {
            name: "file.gguf".to_string()
        }
    );
    assert_eq!(
        err.to_string(),
        "file.gguf failed its checksum, so the damaged download was removed. Start the download again."
    );
    assert!(!dest.exists());
    assert!(!part.exists());
}

#[test]
fn fetch_complete_part_needs_no_request() {
    let tmp = TempDir::new("complete-part");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    fs::write(&part, &data).unwrap();

    let client = OfflineClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        ..FetchOptions::default()
    };
    fetch("http://127.0.0.1:9/file.gguf", &dest, &opts, &client, |_, _| {}).expect("promotes part");
    assert_eq!(client.calls(), 0);
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert!(!part.exists());
}

#[test]
fn fetch_drops_oversized_part() {
    let tmp = TempDir::new("oversized-part");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();
    let server = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: None,
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let mut extra = data.clone();
    extra.extend_from_slice(b"extra");
    fs::write(&part, &extra).unwrap();

    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        ..FetchOptions::default()
    };
    fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).expect("redownloads");
    assert_eq!(server.recorded().len(), 1);
    assert!(!server.recorded()[0].headers.contains_key("range"));
    assert_eq!(fs::read(&dest).unwrap(), data);
}

#[test]
fn fetch_existing_file() {
    let tmp = TempDir::new("existing");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    fs::write(&dest, &data).unwrap();

    let client = OfflineClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        ..FetchOptions::default()
    };
    let mut phases = Vec::new();
    fetch("http://127.0.0.1:9/file.gguf", &dest, &opts, &client, |phase, _| {
        phases.push(phase);
    })
    .expect("existing valid file accepted");
    assert_eq!(client.calls(), 0);
    assert!(!phases.is_empty());
    assert!(phases.iter().all(|&p| p == DownloadPhase::Checking));

    for mine in [b"mine".to_vec(), vec![0u8; data.len()]] {
        fs::write(&dest, &mine).unwrap();
        let err = fetch("http://127.0.0.1:9/file.gguf", &dest, &opts, &client, |_, _| {})
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "file.gguf is already in your model folder but does not match the expected file. Move or delete that file, then download again."
        );
        assert_eq!(fs::read(&dest).unwrap(), mine);
    }
    assert_eq!(client.calls(), 0);
    assert!(!part.exists());
}

#[test]
fn fetch_http_errors() {
    let tmp = TempDir::new("http-errors");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let client = UreqHttpClient::new();

    for (status, expected_words) in [
        (404u16, "is no longer available from org/repo"),
        (401u16, "refused access to org/repo"),
        (403u16, "refused access to org/repo"),
        (503u16, "answered with HTTP 503 for file.gguf"),
    ] {
        let server = LoopbackServer::start(move |_, _| ServerAction::Status {
            code: status,
            body: Vec::new(),
            headers: Vec::new(),
        });
        let dest = tmp.path().join("file.gguf");
        let part = tmp.path().join("file.gguf.part");
        let opts = FetchOptions {
            size: Some(data.len() as u64),
            sha256: Some(&sha),
            label: "org/repo",
            retry_wait: Duration::ZERO,
            ..FetchOptions::default()
        };
        let err = fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains(expected_words), "status {status}: {msg}");
        if status == 401 || status == 403 {
            assert!(msg.contains("accept the model's terms"), "status {status}: {msg}");
        }
        assert_eq!(server.recorded().len(), 1);
        assert!(!dest.exists());
        assert!(!part.exists());
    }
}

#[test]
fn fetch_short_body_and_four_attempt_retry_exhaustion() {
    let tmp = TempDir::new("short-and-retry");
    let data = sample_data();
    let served = data.clone();
    let server = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: None,
    });

    let dest = tmp.path().join("file.gguf");
    let part = tmp.path().join("file.gguf.part");
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64 + 5),
        sha256: None,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };
    let err = fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).unwrap_err();
    assert_eq!(
        err.to_string(),
        "The download of file.gguf stopped at 0.0 of 0.0 GiB. Check your connection, then start it again to resume."
    );
    assert_eq!(fs::read(&part).unwrap(), data);
    assert!(!dest.exists());
    assert_eq!(server.recorded().len(), 2);

    // Offline 4-attempt exhaustion (known size and unknown size).
    let dest2 = tmp.path().join("offline.gguf");
    let offline = OfflineClient::new();
    let opts_known = FetchOptions {
        size: Some(data.len() as u64),
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };
    let err = fetch("http://127.0.0.1:9/offline.gguf", &dest2, &opts_known, &offline, |_, _| {})
        .unwrap_err();
    assert!(err.to_string().contains("stopped at"));
    assert_eq!(offline.calls(), 4);

    let offline2 = OfflineClient::new();
    let opts_unknown = FetchOptions {
        size: None,
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };
    let err = fetch("http://127.0.0.1:9/offline.gguf", &dest2, &opts_unknown, &offline2, |_, _| {})
        .unwrap_err();
    assert!(err.to_string().contains("stopped before it finished"));
    assert_eq!(offline2.calls(), 4);
    assert!(!dest2.exists());
}

#[test]
fn fetch_without_known_size_and_passes_token() {
    let tmp = TempDir::new("unknown-size");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();
    let server = LoopbackServer::start(move |_, call_idx| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: if call_idx == 0 { Some(2000) } else { None },
    });

    let dest = tmp.path().join("file.gguf");
    let token = HubToken::new(TEST_SECRET);
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: None,
        sha256: Some(&sha),
        token: Some(&token),
        retry_wait: Duration::ZERO,
        ..FetchOptions::default()
    };
    fetch(&server.url("/file.gguf"), &dest, &opts, &client, |_, _| {}).expect("resumes without size");
    assert_eq!(fs::read(&dest).unwrap(), data);
    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    let expected_auth = format!("Bearer {TEST_SECRET}");
    assert_eq!(reqs[0].headers.get("authorization"), Some(&expected_auth));
    assert_eq!(reqs[1].headers.get("authorization"), Some(&expected_auth));
    assert_eq!(reqs[1].headers.get("range").map(String::as_str), Some("bytes=2000-"));
}

#[test]
fn cancel_token_follows_both_sources() {
    let outer = CancelToken::new();
    let stop = CancelToken::child(Some(outer.clone()));
    assert!(!stop.wait(Duration::from_millis(10)));
    outer.cancel();
    assert!(stop.is_cancelled());
    assert!(stop.wait(Duration::from_secs(5)));

    let own = CancelToken::new();
    assert!(!own.is_cancelled());
    own.cancel();
    assert!(own.wait(Duration::from_secs(5)));
}

#[test]
fn download_entry_writes_files_and_reports_over_loopback() {
    let tmp = TempDir::new("entry");
    let weights = sample_data();
    let template = b"{{ messages }}".to_vec();
    let item = sample_entry(&weights, &template);

    let weights_path = format!("/org/Alpha-GGUF/resolve/{REV}/sub/Alpha-Q4.gguf");
    let template_path = format!("/org/Alpha-GGUF/resolve/{REV}/chat_template.jinja");
    let w_clone = weights.clone();
    let t_clone = template.clone();
    let wp_clone = weights_path.clone();
    let tp_clone = template_path.clone();

    let server = LoopbackServer::start(move |req, _| {
        if req.path == wp_clone {
            ServerAction::Serve {
                body: w_clone.clone(),
                honour_range: true,
                drop_after: None,
            }
        } else if req.path == tp_clone {
            ServerAction::Serve {
                body: t_clone.clone(),
                honour_range: true,
                drop_after: None,
            }
        } else {
            ServerAction::Status {
                code: 404,
                body: Vec::new(),
                headers: Vec::new(),
            }
        }
    });

    let library = tmp.path().join("models");
    let registry = DownloadRegistry::new();
    let client = UreqHttpClient::new();
    let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
    let opts = DownloadOptions {
        hub_base: &server.base_url,
        retry_wait: Duration::ZERO,
        registry: Some(&registry),
        ..DownloadOptions::default()
    };

    let mut events = Vec::new();
    let mut active_during = Vec::new();
    let result = download_entry_with(&item, &library, &opts, &client, &disk, |state| {
        events.push(state);
        active_during.push(registry.jobs());
    })
    .expect("download_entry succeeds");

    let folder = library.join("org--Alpha-GGUF");
    assert_eq!(fs::read(folder.join("sub").join("Alpha-Q4.gguf")).unwrap(), weights);
    assert_eq!(fs::read(folder.join("chat_template.jinja")).unwrap(), template);
    assert!(!folder.join("sub").join("Alpha-Q4.gguf.part").exists());
    assert!(!folder.join("chat_template.jinja.part").exists());

    assert_eq!(events.first().unwrap().phase, DownloadPhase::Checking);
    assert_eq!(events.first().unwrap().message, "Checking sub/Alpha-Q4.gguf");
    assert_eq!(events.last().unwrap().phase, DownloadPhase::Done);
    assert_eq!(events.last().unwrap().message, "Alpha Q4 is ready");
    assert_eq!(events.last().unwrap().done, item.download_bytes);
    assert_eq!(events.last().unwrap().rate, 0);
    assert!(active_during[0].contains_key("alpha-q4"));
    assert_eq!(active_during[0]["alpha-q4"].id, "alpha-q8");
    assert!(registry.jobs().is_empty());

    let model_path = folder.join("sub").join("Alpha-Q4.gguf").to_string_lossy().into_owned();
    assert_eq!(result.id, "alpha-q8");
    assert_eq!(result.model, model_path);
    assert_eq!(result.folder, folder.to_string_lossy().into_owned());
    assert_eq!(result.preset_name, "Alpha Q4 · 32K");
    assert_eq!(result.settings, item.settings);

    // Second run with files already present makes zero HTTP requests.
    let offline = OfflineClient::new();
    download_entry_with(&item, &library, &opts, &offline, &disk, |_| {})
        .expect("already-installed entry succeeds offline");
    assert_eq!(offline.calls(), 0);
}

#[test]
fn download_refuses_second_job_and_cancels_by_id_or_key() {
    let tmp = TempDir::new("concurrent-job");
    let weights = sample_data();
    let template = b"{{ messages }}".to_vec();
    let item = sample_entry(&weights, &template);

    let hub_base = "http://127.0.0.1:9";
    let mut by_url = BTreeMap::new();
    by_url.insert(
        format!("{hub_base}/org/Alpha-GGUF/resolve/{REV}/sub/Alpha-Q4.gguf"),
        weights.clone(),
    );
    by_url.insert(
        format!("{hub_base}/org/Alpha-GGUF/resolve/{REV}/chat_template.jinja"),
        template.clone(),
    );

    let reached = Arc::new(Gate::new());
    let release = Arc::new(Gate::new());
    let registry = Arc::new(DownloadRegistry::new());
    let library = tmp.path().join("models");

    let item1 = item.clone();
    let lib1 = library.clone();
    let reg1 = Arc::clone(&registry);
    let client1 = GatedClient {
        by_url: by_url.clone(),
        reached: Arc::clone(&reached),
        release: Arc::clone(&release),
    };

    let worker = thread::spawn(move || {
        let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
        let opts = DownloadOptions {
            hub_base,
            retry_wait: Duration::ZERO,
            registry: Some(&reg1),
            ..DownloadOptions::default()
        };
        download_entry_with(&item1, &lib1, &opts, &client1, &disk, |_| {})
    });

    assert!(reached.wait(Duration::from_secs(5)), "worker reached mid-stream");

    let mut second = item.clone();
    second.id = "other-pick".to_string();
    let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
    let opts = DownloadOptions {
        hub_base,
        retry_wait: Duration::ZERO,
        registry: Some(&registry),
        ..DownloadOptions::default()
    };
    let err = download_entry_with(
        &second,
        &library,
        &opts,
        &CountingClient::new(by_url),
        &disk,
        |_| {},
    )
    .unwrap_err();
    assert_eq!(err, DownloadError::AlreadyDownloading);
    assert_eq!(
        err.to_string(),
        "This model is already downloading. Wait for it to finish or cancel it first."
    );

    assert_eq!(registry.jobs().len(), 1);
    assert!(!registry.cancel_download("nope"));
    assert!(registry.cancel_download("alpha-q8"));
    release.open();

    let worker_err = worker.join().expect("worker joined").unwrap_err();
    assert_eq!(worker_err, DownloadError::Cancelled);
    assert!(registry.jobs().is_empty());
    assert!(!registry.cancel_download("alpha-q8"));
}

#[test]
fn download_honours_caller_cancel_token() {
    let tmp = TempDir::new("caller-cancel");
    let item = sample_entry(&sample_data(), b"{{ messages }}");
    let token = CancelToken::new();
    token.cancel();
    let registry = DownloadRegistry::new();
    let client = OfflineClient::new();
    let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
    let opts = DownloadOptions {
        cancel: Some(token),
        hub_base: "http://127.0.0.1:9",
        registry: Some(&registry),
        ..DownloadOptions::default()
    };

    let err = download_entry_with(&item, tmp.path().join("models"), &opts, &client, &disk, |_| {})
        .unwrap_err();
    assert_eq!(err, DownloadError::Cancelled);
    assert_eq!(client.calls(), 0);
    assert!(registry.jobs().is_empty());
}

#[test]
fn download_checks_disk_space() {
    let tmp = TempDir::new("no-space");
    let item = sample_entry(&sample_data(), b"{{ messages }}");
    let registry = DownloadRegistry::new();
    let client = OfflineClient::new();
    let disk = FixedDiskSpace(10);
    let opts = DownloadOptions {
        hub_base: "http://127.0.0.1:9",
        registry: Some(&registry),
        ..DownloadOptions::default()
    };

    let err = download_entry_with(&item, tmp.path().join("models"), &opts, &client, &disk, |_| {})
        .unwrap_err();
    assert!(matches!(err, DownloadError::NoSpace { .. }));
    let msg = err.to_string();
    assert!(msg.starts_with("Free "));
    assert!(msg.ends_with("start the download again."));
    assert_eq!(client.calls(), 0);
    assert!(registry.jobs().is_empty());
}

#[test]
fn download_reports_unwritable_folder() {
    let tmp = TempDir::new("unwritable");
    let blocker = tmp.path().join("models");
    fs::write(&blocker, "a file where the folder should be").unwrap();

    let item = sample_entry(&sample_data(), b"{{ messages }}");
    let registry = DownloadRegistry::new();
    let client = OfflineClient::new();
    let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
    let opts = DownloadOptions {
        hub_base: "http://127.0.0.1:9",
        registry: Some(&registry),
        ..DownloadOptions::default()
    };

    let err = download_entry_with(&item, &blocker, &opts, &client, &disk, |_| {}).unwrap_err();
    assert!(matches!(err, DownloadError::Unwritable { .. }));
    assert!(err.to_string().starts_with("Eva cannot write to the model folder "));
    assert_eq!(client.calls(), 0);
    assert!(registry.jobs().is_empty());
}

#[test]
fn jobs_sharing_a_file_take_turns_and_can_be_cancelled() {
    let tmp = TempDir::new("shared-file");
    let weights = sample_data();
    let mut base_item = sample_entry(&weights, b"");
    base_item.files.truncate(1);
    base_item.download_bytes = weights.len() as u64;

    let hub_base = "http://127.0.0.1:9";
    let mut by_url = BTreeMap::new();
    by_url.insert(
        format!("{hub_base}/org/Alpha-GGUF/resolve/{REV}/sub/Alpha-Q4.gguf"),
        weights.clone(),
    );

    let reached = Arc::new(Gate::new());
    let release = Arc::new(Gate::new());
    let registry = Arc::new(DownloadRegistry::new());
    let library = tmp.path().join("models");

    let mut item_a = base_item.clone();
    item_a.id = "pick-a".to_string();
    item_a.model = "model-a".to_string();

    let reg_a = Arc::clone(&registry);
    let lib_a = library.clone();
    let client_a = GatedClient {
        by_url: by_url.clone(),
        reached: Arc::clone(&reached),
        release: Arc::clone(&release),
    };
    let first = thread::spawn(move || {
        let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
        let opts = DownloadOptions {
            hub_base,
            retry_wait: Duration::ZERO,
            registry: Some(&reg_a),
            ..DownloadOptions::default()
        };
        download_entry_with(&item_a, &lib_a, &opts, &client_a, &disk, |_| {})
    });

    assert!(reached.wait(Duration::from_secs(5)));

    let mut item_b = base_item.clone();
    item_b.id = "pick-b".to_string();
    item_b.model = "model-b".to_string();
    let reg_b = Arc::clone(&registry);
    let lib_b = library.clone();
    let by_url_b = by_url.clone();
    let second = thread::spawn(move || {
        let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
        let client_b = CountingClient::new(by_url_b);
        let opts = DownloadOptions {
            hub_base,
            retry_wait: Duration::ZERO,
            registry: Some(&reg_b),
            ..DownloadOptions::default()
        };
        download_entry_with(&item_b, &lib_b, &opts, &client_b, &disk, |_| {})
    });

    // Wait until model-b is registered and waiting on the file claim.
    for _ in 0..100 {
        if registry.jobs().contains_key("model-b") {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(registry.jobs().contains_key("model-b"));
    assert!(registry.cancel_download("pick-b"));
    assert_eq!(second.join().unwrap().unwrap_err(), DownloadError::Cancelled);

    // Start model-c, then release model-a so model-c sees the finished file and makes 0 requests.
    let mut item_c = base_item.clone();
    item_c.id = "pick-c".to_string();
    item_c.model = "model-c".to_string();
    let reg_c = Arc::clone(&registry);
    let lib_c = library.clone();
    let idle = Arc::new(CountingClient::new(by_url));
    let idle_c = Arc::clone(&idle);
    let third = thread::spawn(move || {
        let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
        let opts = DownloadOptions {
            hub_base,
            retry_wait: Duration::ZERO,
            registry: Some(&reg_c),
            ..DownloadOptions::default()
        };
        download_entry_with(&item_c, &lib_c, &opts, idle_c.as_ref(), &disk, |_| {})
    });

    for _ in 0..100 {
        if registry.jobs().contains_key("model-c") {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    release.open();

    first.join().unwrap().expect("first succeeds");
    third.join().unwrap().expect("third succeeds");
    assert_eq!(idle.calls(), 0);
    assert_eq!(
        fs::read(library.join("org--Alpha-GGUF").join("sub").join("Alpha-Q4.gguf")).unwrap(),
        weights
    );
    assert!(registry.jobs().is_empty());
}

#[test]
fn download_refuses_escaping_path() {
    let tmp = TempDir::new("escape");
    let data = sample_data();
    let registry = DownloadRegistry::new();
    let client = OfflineClient::new();
    let disk = FixedDiskSpace(10 * 1024 * 1024 * 1024);
    let opts = DownloadOptions {
        hub_base: "http://127.0.0.1:9",
        registry: Some(&registry),
        ..DownloadOptions::default()
    };

    let abs_escape = tmp.path().join("x.gguf").to_string_lossy().into_owned();
    for bad_name in ["../x.gguf", "sub/../../x.gguf", abs_escape.as_str(), "."] {
        let mut item = sample_entry(&data, b"");
        item.files = vec![CatalogFile {
            repo: "org/Alpha-GGUF".to_string(),
            revision: REV.to_string(),
            path: "x.gguf".to_string(),
            name: bad_name.to_string(),
            bytes: data.len() as u64,
            sha256: Some(sha256_hex(&data)),
            role: FileRole::Weights,
        }];
        let err = download_entry_with(&item, tmp.path().join("models"), &opts, &client, &disk, |_| {})
            .unwrap_err();
        assert!(matches!(err, DownloadError::UnsafePath { .. }), "bad_name={bad_name}: {err:?}");
        assert_eq!(
            err.to_string(),
            "Hugging Face listed a file path that Eva will not write. Choose another file."
        );
    }
    assert_eq!(client.calls(), 0);
    assert!(registry.jobs().is_empty());
}

#[test]
fn cross_host_redirect_strips_authorization_token() {
    let tmp = TempDir::new("redirect-strip");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();

    // CDN server on a different loopback port (different origin).
    let cdn = LoopbackServer::start(move |_, _| ServerAction::Serve {
        body: served.clone(),
        honour_range: true,
        drop_after: None,
    });
    let cdn_target = cdn.url("/cdn-blob/file.gguf");

    // Hub server redirects 302 to the CDN server.
    let hub = LoopbackServer::start(move |_, _| ServerAction::Status {
        code: 302,
        body: Vec::new(),
        headers: vec![("Location".to_string(), cdn_target.clone())],
    });

    let dest = tmp.path().join("file.gguf");
    let token = HubToken::new(TEST_SECRET);
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        token: Some(&token),
        ..FetchOptions::default()
    };

    fetch(&hub.url("/org/repo/resolve/main/file.gguf"), &dest, &opts, &client, |_, _| {})
        .expect("redirected download succeeds");

    assert_eq!(fs::read(&dest).unwrap(), data);

    let hub_reqs = hub.recorded();
    assert_eq!(hub_reqs.len(), 1);
    assert_eq!(
        hub_reqs[0].headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {TEST_SECRET}").as_str())
    );

    let cdn_reqs = cdn.recorded();
    assert_eq!(cdn_reqs.len(), 1);
    assert!(
        !cdn_reqs[0].headers.contains_key("authorization"),
        "Authorization header must never be sent to a redirected host: {:?}",
        cdn_reqs[0].headers
    );
}

#[test]
fn same_origin_redirect_preserves_authorization_token() {
    let tmp = TempDir::new("redirect-same-origin");
    let data = sample_data();
    let sha = sha256_hex(&data);
    let served = data.clone();

    let server = LoopbackServer::start(move |req, _| {
        if req.path == "/start" {
            ServerAction::Status {
                code: 302,
                body: Vec::new(),
                headers: vec![("Location".to_string(), "/final".to_string())],
            }
        } else {
            ServerAction::Serve {
                body: served.clone(),
                honour_range: true,
                drop_after: None,
            }
        }
    });

    let dest = tmp.path().join("file.gguf");
    let token = HubToken::new(TEST_SECRET);
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        size: Some(data.len() as u64),
        sha256: Some(&sha),
        token: Some(&token),
        ..FetchOptions::default()
    };

    fetch(&server.url("/start"), &dest, &opts, &client, |_, _| {})
        .expect("same-origin redirect succeeds");

    let reqs = server.recorded();
    assert_eq!(reqs.len(), 2);
    let expected = format!("Bearer {TEST_SECRET}");
    assert_eq!(reqs[0].headers.get("authorization"), Some(&expected));
    assert_eq!(reqs[1].headers.get("authorization"), Some(&expected));
}

#[test]
fn non_loopback_http_url_is_refused() {
    let tmp = TempDir::new("insecure-url");
    let dest = tmp.path().join("file.gguf");
    let client = UreqHttpClient::new();
    let opts = FetchOptions::default();

    let err = fetch("http://example.com/model.gguf", &dest, &opts, &client, |_, _| {}).unwrap_err();
    assert!(matches!(err, DownloadError::InsecureUrl { .. }));

    // A loopback server redirecting to a non-loopback http:// URL must also be refused.
    let server = LoopbackServer::start(|_, _| ServerAction::Status {
        code: 302,
        body: Vec::new(),
        headers: vec![("Location".to_string(), "http://example.com/downgraded.gguf".to_string())],
    });
    let err = fetch(&server.url("/model.gguf"), &dest, &opts, &client, |_, _| {}).unwrap_err();
    assert!(matches!(err, DownloadError::InsecureUrl { .. }));
}

#[test]
fn hub_token_is_redacted_in_debug_and_errors() {
    let token = HubToken::new(TEST_SECRET);
    let debug = format!("{token:?}");
    assert_eq!(debug, "HubToken(\"[REDACTED]\")");
    assert!(!debug.contains(TEST_SECRET));

    let server = LoopbackServer::start(|_, _| ServerAction::Status {
        code: 401,
        body: Vec::new(),
        headers: Vec::new(),
    });
    let tmp = TempDir::new("token-not-in-error");
    let client = UreqHttpClient::new();
    let opts = FetchOptions {
        token: Some(&token),
        label: "org/repo",
        ..FetchOptions::default()
    };
    let err = fetch(&server.url("/f"), tmp.path().join("f"), &opts, &client, |_, _| {})
        .unwrap_err();
    assert!(!err.to_string().contains(TEST_SECRET));
    assert!(!format!("{err:?}").contains(TEST_SECRET));
}

#[test]
fn hub_revision_reads_listing_and_same_file_compares() {
    let sha_a = "a".repeat(64);
    let sha_upper = "AB".repeat(32);
    let pinned_body = serde_json::json!({
        "id": "org/Alpha",
        "sha": REV,
        "siblings": [
            {
                "rfilename": "Alpha-Q4.gguf",
                "size": 100,
                "blobId": "bAlpha-Q4.gguf",
                "lfs": { "sha256": sha_a }
            },
            {
                "rfilename": "template.jinja",
                "size": 7,
                "blobId": "t".repeat(40)
            }
        ],
        "cardData": { "license": "mit" }
    })
    .to_string();

    let head_body = serde_json::json!({
        "id": "org/Alpha",
        "sha": REV,
        "siblings": [
            {
                "rfilename": "x.gguf",
                "size": 1,
                "blobId": "bx",
                "lfs": { "sha256": sha_upper }
            }
        ],
        "cardData": {}
    })
    .to_string();

    let pinned_path = format!("/api/models/org/Alpha/revision/{REV}?blobs=true");
    let head_path = "/api/models/org/Alpha?blobs=true".to_string();
    let p_clone = pinned_path.clone();
    let h_clone = head_path.clone();

    let server = LoopbackServer::start(move |req, _| {
        if req.path == p_clone {
            ServerAction::Status {
                code: 200,
                body: pinned_body.as_bytes().to_vec(),
                headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            }
        } else if req.path == h_clone {
            ServerAction::Status {
                code: 200,
                body: head_body.as_bytes().to_vec(),
                headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            }
        } else {
            ServerAction::Status {
                code: 404,
                body: Vec::new(),
                headers: Vec::new(),
            }
        }
    });

    let client = UreqHttpClient::new();
    let rev = hub_revision_with("org/Alpha", Some(REV), None, &server.base_url, &client)
        .expect("pinned revision");
    assert_eq!(rev.commit, REV);
    assert_eq!(rev.licence, "mit");
    assert_eq!(
        rev.files["Alpha-Q4.gguf"],
        HubFileInfo {
            bytes: Some(100),
            sha256: Some("a".repeat(64)),
            blob: Some("bAlpha-Q4.gguf".to_string()),
        }
    );
    assert_eq!(rev.files["template.jinja"].sha256, None);

    let head = hub_revision_with("org/Alpha", None, None, &server.base_url, &client)
        .expect("head revision");
    assert_eq!(head.files["x.gguf"].sha256, Some("ab".repeat(32)));

    // same_file checks
    let f1 = HubFileInfo {
        bytes: Some(100),
        sha256: Some("a".repeat(64)),
        blob: Some("b1".to_string()),
    };
    let f2 = HubFileInfo {
        bytes: Some(100),
        sha256: Some("a".repeat(64)),
        blob: Some("b2".to_string()),
    };
    let f3 = HubFileInfo {
        bytes: Some(101),
        sha256: Some("a".repeat(64)),
        blob: Some("b1".to_string()),
    };
    let t1 = HubFileInfo {
        bytes: Some(7),
        sha256: None,
        blob: Some("t".repeat(40)),
    };
    let t2 = HubFileInfo {
        bytes: Some(7),
        sha256: None,
        blob: Some("u".repeat(40)),
    };
    assert!(same_file(&f1, &f2));
    assert!(!same_file(&f1, &f3));
    assert!(same_file(&t1, &t1));
    assert!(!same_file(&t1, &t2));
}

#[test]
fn hub_revision_failures_are_one_sentence() {
    let lora_rev = "3333333333333333333333333333333333333333";
    let client = UreqHttpClient::new();

    let cases: Vec<(&str, u16, Vec<u8>, &str)> = vec![
        (
            "gone",
            404,
            b"{}".to_vec(),
            "Hugging Face no longer lists org/Lora at revision 333333333333",
        ),
        ("refused-401", 401, b"{}".to_vec(), "Hugging Face refused to list org/Lora"),
        ("refused-403", 403, b"{}".to_vec(), "Hugging Face refused to list org/Lora"),
        ("busy", 503, b"{}".to_vec(), "Hugging Face answered with HTTP 503 for org/Lora"),
        ("garbled", 200, b"not json".to_vec(), "cannot read"),
        ("shapeless", 200, br#"{"sha":"main","siblings":[]}"#.to_vec(), "cannot read"),
        (
            "bad-sibling",
            200,
            format!(r#"{{"sha":"{lora_rev}","siblings":[{{"size":3}}]}}"#).into_bytes(),
            "cannot read",
        ),
    ];

    for (name, code, body, expected_words) in cases {
        let server = LoopbackServer::start(move |_, _| ServerAction::Status {
            code,
            body: body.clone(),
            headers: Vec::new(),
        });
        let err = hub_revision_with("org/Lora", Some(lora_rev), None, &server.base_url, &client)
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains(expected_words), "case {name}: {msg}");
        assert!(msg.ends_with('.'), "case {name}: {msg}");
        assert!(!msg.contains('\n'), "case {name}: {msg}");
    }

    let offline = OfflineClient::new();
    let err = hub_revision_with("org/Lora", Some(lora_rev), None, "http://127.0.0.1:9", &offline)
        .unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("Hugging Face did not answer for org/Lora"));
    assert!(msg.ends_with('.'));
    assert!(!msg.contains('\n'));
}

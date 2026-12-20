//! Translated library tests from `tests/test_setup_engines.py` (63 tests),
//! plus archive-safety tests (zip/tar path traversal & link escapes) and loopback HTTP tests.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_engines::{
    available_engines, choose_backend, clear, complete, detect, engine_support, fetch, git_clone,
    gutted, info, install, installed_backend, linux_adapters_in, move_into_place, needs_clear,
    newest_assets, nvidia_cuda, nvidia_gpu, parse_windows_reg_query, pick, pinned_llama,
    pinned_strata, plan, program_for_repo, resolve_backend, revision, strata_choice, strata_source,
    unpack, unsloth_build, unsloth_cuda, unsloth_cuda_builds, unsloth_installed, unsloth_plan,
    vendors_from, vulkan_loader, wanted, Asset, AssetCatalog, Backend, CancelToken, CommandOutput,
    EngineError, EngineHost, HttpClient, HttpError, HttpStream, InstallOptions, ProgressEvent,
    System, UreqHttpClient, Vendor, ENGINES, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET, PINNED_LLAMA,
    PINNED_STRATA, PINNED_UNSLOTH, STRATA_COMMIT, STRATA_REPO, STRATA_TARGET, UNSLOTH_REPO,
    UNSLOTH_TAG, UNSLOTH_TARGET, WSL_NVIDIA_SMI,
};
use flate2::write::GzEncoder;
use flate2::Compression;
use ring::digest::{Context, SHA256};
use serde_json::{json, Value};
use tempfile::TempDir;
use zip::write::SimpleFileOptions;

const PINNED_COMMIT: &str = "c6f6427d9de9016fd92d13e29740f65625261df7";
const UNSLOTH_MAC: &str = "llama-b12649-mix-c7059d6-bin-macos-arm64.tar.gz";

fn sha256_hex(data: &[u8]) -> String {
    let mut ctx = Context::new(&SHA256);
    ctx.update(data);
    let digest = ctx.finish();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest.as_ref() {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn tarball(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut builder = tar::Builder::new(&mut encoder);
        for &(name, body) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, name, body)
                .expect("append tar entry");
        }
        builder.finish().expect("finish tar");
    }
    encoder.finish().expect("finish gzip")
}

fn zipped(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        for &(name, body) in files {
            writer.start_file(name, opts).expect("start zip file");
            writer.write_all(body).expect("write zip entry");
        }
        writer.finish().expect("finish zip");
    }
    cursor.into_inner()
}

fn asset_for(name: &str, body: &[u8], repo: &str, tag: &str, target: &str) -> Asset {
    Asset::new(repo, tag, name, target, sha256_hex(body), body.len() as u64)
}

fn llama_asset(name: &str, body: &[u8]) -> Asset {
    asset_for(name, body, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET)
}

fn halves(body: &[u8]) -> Vec<Vec<u8>> {
    let mid = body.len() / 2;
    vec![body[..mid].to_vec(), body[mid..].to_vec()]
}

// ---------------------------------------------------------------------------
// Fake HTTP client
// ---------------------------------------------------------------------------

struct ChunkReader {
    chunks: VecDeque<Vec<u8>>,
    fail_after: Option<String>,
    between: Option<Box<dyn FnMut() + Send>>,
    started: bool,
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if let Some(front) = self.chunks.front_mut() {
            if self.started {
                if let Some(cb) = self.between.as_mut() {
                    cb();
                }
            }
            self.started = true;
            let n = front.len().min(buf.len());
            buf[..n].copy_from_slice(&front[..n]);
            if n == front.len() {
                self.chunks.pop_front();
            } else {
                front.drain(..n);
            }
            return Ok(n);
        }
        if let Some(msg) = self.fail_after.take() {
            return Err(io::Error::new(io::ErrorKind::ConnectionReset, msg));
        }
        Ok(0)
    }
}

enum FakeReply {
    Stream {
        status: u16,
        headers: BTreeMap<String, String>,
        chunks: Vec<Vec<u8>>,
        fail_after: Option<String>,
        between: Option<Box<dyn FnMut() + Send>>,
    },
    TransportErr(String),
}

impl FakeReply {
    fn ok(chunks: Vec<Vec<u8>>) -> Self {
        Self::Stream {
            status: 200,
            headers: BTreeMap::new(),
            chunks,
            fail_after: None,
            between: None,
        }
    }

    fn ok_bytes(body: &[u8]) -> Self {
        Self::ok(vec![body.to_vec()])
    }

    fn json(value: Value) -> Self {
        Self::ok_bytes(value.to_string().as_bytes())
    }

    fn status(code: u16) -> Self {
        Self::Stream {
            status: code,
            headers: BTreeMap::new(),
            chunks: Vec::new(),
            fail_after: None,
            between: None,
        }
    }

    fn partial(start: usize, chunks: Vec<Vec<u8>>, total: usize) -> Self {
        let mut headers = BTreeMap::new();
        headers.insert(
            "content-range".to_string(),
            format!("bytes {start}-{}/{total}", total.saturating_sub(1)),
        );
        Self::Stream {
            status: 206,
            headers,
            chunks,
            fail_after: None,
            between: None,
        }
    }

    fn drop_after(chunks: Vec<Vec<u8>>, err: &str) -> Self {
        Self::Stream {
            status: 200,
            headers: BTreeMap::new(),
            chunks,
            fail_after: Some(err.to_string()),
            between: None,
        }
    }

    fn with_between(chunks: Vec<Vec<u8>>, cb: impl FnMut() + Send + 'static) -> Self {
        Self::Stream {
            status: 200,
            headers: BTreeMap::new(),
            chunks,
            fail_after: None,
            between: Some(Box::new(cb)),
        }
    }

    fn transport_err(msg: &str) -> Self {
        Self::TransportErr(msg.to_string())
    }
}

#[derive(Debug, Clone)]
struct RecordedCall {
    url: String,
    headers: Vec<(String, String)>,
    timeout: Duration,
}

#[derive(Default)]
struct FakeHttp {
    replies: Mutex<VecDeque<FakeReply>>,
    calls: Mutex<Vec<RecordedCall>>,
}

impl FakeHttp {
    fn push(&self, reply: FakeReply) {
        self.replies.lock().unwrap().push_back(reply);
    }

    fn calls(&self) -> Vec<RecordedCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl HttpClient for FakeHttp {
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        self.calls.lock().unwrap().push(RecordedCall {
            url: url.to_string(),
            headers: headers.to_vec(),
            timeout,
        });
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected HTTP request to {url}"));
        match reply {
            FakeReply::TransportErr(message) => Err(HttpError::Transport { message }),
            FakeReply::Stream {
                status,
                headers,
                chunks,
                fail_after,
                between,
            } => Ok(HttpStream {
                status,
                headers,
                body: Box::new(ChunkReader {
                    chunks: chunks.into(),
                    fail_after,
                    between,
                    started: false,
                }),
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Fake Host
// ---------------------------------------------------------------------------

type CmdFn = Box<dyn Fn(&Path, &[&str], &[(&str, &str)], Duration) -> io::Result<CommandOutput> + Send + Sync>;
type CancellableCmdFn = Box<dyn Fn(&Path, &[&str], &[(&str, &str)], Option<&CancelToken>) -> Result<i32, EngineError> + Send + Sync>;
type ReplaceFn = Box<dyn Fn(&Path, &Path) -> io::Result<()> + Send + Sync>;
type RemoveFn = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

struct FakeHost {
    system: System,
    arch: String,
    which_map: HashMap<String, PathBuf>,
    files: BTreeSet<PathBuf>,
    env: HashMap<String, String>,
    drm_root: PathBuf,
    linux_vulkan_lib: bool,
    windows_rows: Vec<(String, String)>,
    server_running: bool,
    runtime_ready: HashMap<String, bool>,
    flash_config: bool,
    free_bytes: u64,
    http: FakeHttp,
    cmd_handler: Option<CmdFn>,
    cancellable_handler: Option<CancellableCmdFn>,
    replace_handler: Option<ReplaceFn>,
    remove_handler: Option<RemoveFn>,
    sleeps: Mutex<Vec<Duration>>,
}

impl FakeHost {
    fn new(system: System, arch: &str, drm_root: PathBuf) -> Self {
        Self {
            system,
            arch: arch.to_string(),
            which_map: HashMap::new(),
            files: BTreeSet::new(),
            env: HashMap::new(),
            drm_root,
            linux_vulkan_lib: false,
            windows_rows: Vec::new(),
            server_running: false,
            runtime_ready: HashMap::new(),
            flash_config: false,
            free_bytes: 100_000_000_000,
            http: FakeHttp::default(),
            cmd_handler: None,
            cancellable_handler: None,
            replace_handler: None,
            remove_handler: None,
            sleeps: Mutex::new(Vec::new()),
        }
    }

    fn linux_x64(tmp: &Path) -> Self {
        Self::new(System::Linux, "x86_64", tmp.join("drm"))
    }

    fn set_nvidia(&mut self, gpu_name: &str, compute_caps: &str, driver_line: &str) {
        self.which_map
            .insert("nvidia-smi".to_string(), PathBuf::from("/usr/bin/nvidia-smi"));
        let name = gpu_name.to_string();
        let caps = compute_caps.to_string();
        let line = driver_line.to_string();
        self.cmd_handler = Some(Box::new(move |prog, args, _env, _timeout| {
            let bin = prog.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if bin == "nvidia-smi" {
                if args.first() == Some(&"--query-gpu=name") {
                    return Ok(CommandOutput {
                        status: 0,
                        stdout: format!("{name}\n"),
                        stderr: String::new(),
                    });
                }
                if args.first() == Some(&"--query-gpu=compute_cap") {
                    return Ok(CommandOutput {
                        status: 0,
                        stdout: caps.clone(),
                        stderr: String::new(),
                    });
                }
                if args.is_empty() {
                    return Ok(CommandOutput {
                        status: 0,
                        stdout: line.clone(),
                        stderr: String::new(),
                    });
                }
            }
            Err(io::Error::new(io::ErrorKind::NotFound, "unexpected command"))
        }));
    }

    fn add_linux_vendor(&self, card: &str, hex_code: &str) {
        let dir = self.drm_root.join(card).join("device");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("vendor"), format!("{hex_code}\n")).unwrap();
    }

    fn set_git(&mut self, enabled: bool) {
        if enabled {
            self.which_map
                .insert("git".to_string(), PathBuf::from("/usr/bin/git"));
        } else {
            self.which_map.remove("git");
        }
    }

    fn install_fake_git(&mut self, fresh_head: &str, stale_head: &str) -> Arc<Mutex<Vec<String>>> {
        let cloned_tags: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let tags_ref = Arc::clone(&cloned_tags);
        let fresh = fresh_head.to_string();
        let stale = stale_head.to_string();

        self.cancellable_handler = Some(Box::new(move |_prog, args, _env, _cancel| {
            // args: ["clone", "--quiet", "--depth", "1", "--branch", tag, url, dest]
            let tag = args[5].to_string();
            let dest = Path::new(args[7]);
            tags_ref.lock().unwrap().push(tag.clone());
            fs::create_dir_all(dest.join(".git")).unwrap();
            fs::write(dest.join("server.py"), tag).unwrap();
            Ok(0)
        }));

        let prev_cmd = self.cmd_handler.take();
        self.cmd_handler = Some(Box::new(move |prog, args, env, timeout| {
            let bin = prog.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if bin == "git" && args.len() >= 4 && args[0] == "-C" && args[2] == "rev-parse" {
                let checkout = Path::new(args[1]);
                if !checkout.join(".git").exists() {
                    return Ok(CommandOutput {
                        status: 128,
                        stdout: String::new(),
                        stderr: String::new(),
                    });
                }
                let head = if checkout.join("server.py").exists() {
                    fresh.clone()
                } else {
                    stale.clone()
                };
                return Ok(CommandOutput {
                    status: 0,
                    stdout: format!("{head}\n"),
                    stderr: String::new(),
                });
            }
            if let Some(prev) = &prev_cmd {
                return prev(prog, args, env, timeout);
            }
            Err(io::Error::new(io::ErrorKind::NotFound, "unexpected command"))
        }));

        cloned_tags
    }
}

impl EngineHost for FakeHost {
    fn system(&self) -> System {
        self.system
    }

    fn arch(&self) -> String {
        self.arch.clone()
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        self.which_map.get(program).cloned()
    }

    fn file_exists(&self, path: &Path) -> bool {
        if self.files.contains(path) || path.is_file() {
            return true;
        }
        let norm = path.to_string_lossy().replace('\\', "/");
        self.files
            .iter()
            .any(|p| p.to_string_lossy().replace('\\', "/") == norm)
    }

    fn path_exists(&self, path: &Path) -> bool {
        self.file_exists(path) || path.exists()
    }

    fn env_var(&self, key: &str) -> Option<String> {
        self.env.get(key).cloned()
    }

    fn run_command(
        &self,
        program: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> io::Result<CommandOutput> {
        if let Some(handler) = &self.cmd_handler {
            handler(program, args, env, timeout)
        } else {
            Err(io::Error::new(io::ErrorKind::NotFound, "no command handler"))
        }
    }

    fn run_command_cancellable(
        &self,
        program: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        cancel: Option<&CancelToken>,
    ) -> Result<i32, EngineError> {
        if let Some(handler) = &self.cancellable_handler {
            handler(program, args, env, cancel)
        } else {
            Err(EngineError::Git("no cancellable handler".to_string()))
        }
    }

    fn linux_drm_root(&self) -> PathBuf {
        self.drm_root.clone()
    }

    fn linux_find_vulkan_library(&self) -> bool {
        self.linux_vulkan_lib
    }

    fn windows_display_adapters(&self) -> Vec<(String, String)> {
        self.windows_rows.clone()
    }

    fn server_running(&self) -> bool {
        self.server_running
    }

    fn runtime_binary_exists(&self, data_dir: &Path, target: &str, exe: &str) -> bool {
        if let Some(&ready) = self.runtime_ready.get(target) {
            return ready;
        }
        eva_engines::find_runtime_binary(self.system, data_dir, target, exe)
    }

    fn flash_config_exists(&self, _data_dir: &Path) -> bool {
        self.flash_config
    }

    fn free_space(&self, _path: &Path) -> io::Result<u64> {
        Ok(self.free_bytes)
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.http
    }

    fn sleep(&self, duration: Duration, _cancel: Option<&CancelToken>) {
        self.sleeps.lock().unwrap().push(duration);
    }

    fn fetch_retry_wait(&self) -> Duration {
        Duration::ZERO
    }

    fn replace_path(&self, src: &Path, dst: &Path) -> io::Result<()> {
        if let Some(handler) = &self.replace_handler {
            handler(src, dst)
        } else {
            fs::rename(src, dst)
        }
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        if let Some(handler) = &self.remove_handler {
            handler(path)
        } else {
            fs::remove_dir_all(path)
        }
    }
}

fn scratch_dirs(data: &Path) -> Vec<String> {
    fs::read_dir(data)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.starts_with("engine-"))
        .collect()
}

fn other_build(data: &Path) -> PathBuf {
    let folder = data.join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(folder.join("old")).unwrap();
    fs::write(folder.join("old").join("llama-server"), "old engine").unwrap();
    fs::write(
        folder.join("llama-old.tar.gz.installed"),
        format!("sha256:{}", "0".repeat(64)),
    )
    .unwrap();
    folder
}

// ===========================================================================
// PinTest (2 tests)
// ===========================================================================

#[test]
fn test_pinned_assets_match_the_recorded_release() {
    let expected_release: HashMap<&str, (&str, u64)> = HashMap::from([
        (
            "llama-b12633-bin-win-cuda-13.5-x64.zip",
            ("5fadbb7d1f4b7e612f77c7b626c60445d5d1fc9d990425ee7f37d5f17a8c68ad", 225_649_717),
        ),
        (
            "cudart-llama-bin-win-cuda-13.5-x64.zip",
            ("c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba", 426_314_199),
        ),
        (
            "llama-b12633-bin-win-vulkan-x64.zip",
            ("720d59998a51423a1c50c99326a5d5358b80e89d75f8fdafc50a26479d1bad68", 38_877_434),
        ),
        (
            "llama-b12633-bin-win-cpu-x64.zip",
            ("bad9fe0c1b554bcb1ce5630d66ad34a2285a8b390400513cc02f56feafd62c8e", 25_038_006),
        ),
        (
            "llama-b12633-bin-ubuntu-cuda-13.5-x64.tar.gz",
            ("d1078e7581e9a681c2b2cce0ba8ca841ef554b242627425a1d7ee0a0bbfb5267", 224_449_189),
        ),
        (
            "cudart-llama-b12633-bin-ubuntu-cuda-13.5-x64.tar.gz",
            ("96bc888cb8ad7b19e3c9f67050258af16860b47e74124e274128337c110cba6e", 444_078_909),
        ),
        (
            "llama-b12633-bin-ubuntu-vulkan-x64.tar.gz",
            ("33223bb1f421eb4120210fc61648acf1f7ba8deece1183c63af417c80a9ff013", 36_909_894),
        ),
        (
            "llama-b12633-bin-ubuntu-x64.tar.gz",
            ("9c4a2c1bd1437f22831e0b56cc75329b321bac87225ffb5c83cd8d13b1f44fa2", 23_225_608),
        ),
        (
            "llama-b12633-bin-macos-arm64.tar.gz",
            ("99657876053df9004753d92075813bbb3b484e79f8a402809b51d00c8c540062", 16_600_069),
        ),
        (
            "strata-inkling-0.1.65-windows-x86_64-cuda-cuda13.tar.gz",
            ("484e7d39d8767b40ac3a946432effaf3874e8ff04660c873a0fe97d6d758a5df", 411_426_893),
        ),
        (
            "strata-inkling-0.1.65-linux-x86_64-cuda-cuda13.tar.gz",
            ("b5131c902915851098dce383c88b1c4a7418aa2a5047892882e86f6a369dbf86", 432_654_826),
        ),
    ]);

    let llama_count: usize = PINNED_LLAMA.iter().map(|(_, rows)| rows.len()).sum();
    assert_eq!(llama_count, 9);
    assert_eq!(PINNED_STRATA.len(), 2);

    for &(_, rows) in PINNED_LLAMA {
        for asset in rows {
            assert_eq!(asset.sha256.len(), 64);
            assert!(asset.size > 0);
            assert_eq!(expected_release[asset.name], (asset.sha256, asset.size));
            assert_eq!(
                (asset.repo, asset.tag, asset.target),
                ("ggml-org/llama.cpp", "b12633", "llama-native-b12633")
            );
        }
    }
    for &(sys, asset) in PINNED_STRATA {
        assert!(asset.name.contains(&format!("{}-x86_64", sys.as_str())));
        assert_eq!(expected_release[asset.name], (asset.sha256, asset.size));
        assert_eq!(
            (asset.repo, asset.tag, asset.target),
            ("Niko1221/Strata", "v0.2.19", "strata-inkling-0.1.65")
        );
    }
    assert_eq!(STRATA_COMMIT, PINNED_COMMIT);
}

#[test]
fn test_wanted_assets_per_system() {
    let catalog = AssetCatalog::pinned();
    assert_eq!(
        wanted(&catalog, Backend::Cuda, System::Windows, true)
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        vec![
            "llama-b12633-bin-win-cuda-13.5-x64.zip",
            "cudart-llama-bin-win-cuda-13.5-x64.zip",
            "strata-inkling-0.1.65-windows-x86_64-cuda-cuda13.tar.gz",
        ]
    );
    assert_eq!(
        wanted(&catalog, Backend::Vulkan, System::Linux, false)
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        vec!["llama-b12633-bin-ubuntu-vulkan-x64.tar.gz"]
    );
    assert_eq!(
        wanted(&catalog, Backend::Metal, System::Macos, false)
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        vec!["llama-b12633-bin-macos-arm64.tar.gz"]
    );
    let mut cpu = wanted(&catalog, Backend::Cpu, System::Linux, false);
    cpu.clear();
    assert_eq!(pinned_llama(System::Linux, Backend::Cpu).len(), 1);
}

// ===========================================================================
// DetectTest (11 tests)
// ===========================================================================

#[test]
fn test_backend_choice_follows_gpu_vendor() {
    let cases: &[(bool, &[Vendor], bool, Backend, Option<Vendor>, &str)] = &[
        (true, &[Vendor::Nvidia], true, Backend::Cuda, Some(Vendor::Nvidia), "NVIDIA GPU detected"),
        (true, &[Vendor::Nvidia, Vendor::Intel], false, Backend::Cuda, Some(Vendor::Nvidia), "CUDA build"),
        (false, &[Vendor::Amd, Vendor::Intel], true, Backend::Vulkan, Some(Vendor::Amd), "AMD GPU detected"),
        (false, &[Vendor::Nvidia, Vendor::Intel], true, Backend::Vulkan, Some(Vendor::Nvidia), "did not respond"),
        (false, &[Vendor::Intel], true, Backend::Vulkan, Some(Vendor::Intel), "Intel GPU detected"),
        (false, &[Vendor::Amd], false, Backend::Cpu, Some(Vendor::Amd), "no Vulkan loader"),
        (false, &[Vendor::Nvidia, Vendor::Intel], false, Backend::Cpu, Some(Vendor::Nvidia), "no Vulkan loader"),
        (false, &[Vendor::Intel], false, Backend::Cpu, Some(Vendor::Intel), "no Vulkan loader"),
        (false, &[], true, Backend::Cpu, None, "No supported GPU"),
        (false, &[], false, Backend::Cpu, None, "No supported GPU"),
    ];
    for &(nvidia, vendors, vulkan, exp_backend, exp_vendor, words) in cases {
        let set: BTreeSet<Vendor> = vendors.iter().copied().collect();
        for sys in [System::Windows, System::Linux] {
            let (backend, vendor, reason) = choose_backend(sys, nvidia, &set, vulkan);
            assert_eq!((backend, vendor), (exp_backend, exp_vendor));
            assert!(reason.contains(words), "reason was: {reason}");
            assert!(reason.ends_with('.'));
        }
    }
}

#[test]
fn test_linux_adapter_scan_reads_vendor_ids() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("drm");
    for (card, code) in [("card0", "0x1002\n"), ("card1", "0x8086\n")] {
        fs::create_dir_all(root.join(card).join("device")).unwrap();
        fs::write(root.join(card).join("device").join("vendor"), code).unwrap();
    }
    fs::create_dir_all(root.join("card2").join("device").join("vendor")).unwrap();
    assert_eq!(
        linux_adapters_in(&root),
        BTreeSet::from([Vendor::Amd, Vendor::Intel])
    );

    let other = tmp.path().join("other");
    fs::create_dir_all(other.join("card0").join("device")).unwrap();
    fs::write(other.join("card0").join("device").join("vendor"), "0x1af4\n").unwrap();
    assert_eq!(linux_adapters_in(&other), BTreeSet::new());
    assert_eq!(linux_adapters_in(&tmp.path().join("missing")), BTreeSet::new());
}

#[test]
fn test_windows_device_ids_map_to_vendors() {
    let rows = vec![
        (r"PCI\VEN_10DE&DEV_2684".to_string(), "x".to_string()),
        (r"pci\ven_8086&dev_a780".to_string(), "y".to_string()),
        (r"ROOT\BasicDisplay".to_string(), "z".to_string()),
    ];
    assert_eq!(
        vendors_from(&rows),
        BTreeSet::from([Vendor::Nvidia, Vendor::Intel])
    );
    assert_eq!(vendors_from(&[]), BTreeSet::new());
}

#[test]
fn test_windows_registry_scan_lists_display_adapters() {
    let reg_out = r"
HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000
    MatchingDeviceId    REG_SZ    PCI\VEN_1002&DEV_744C
    DriverDesc    REG_SZ    RX

HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0001
    MatchingDeviceId    REG_SZ    pci\ven_8086&dev_a780

HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0002
    DriverDesc    REG_SZ    No device id

HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\Properties
    MatchingDeviceId    REG_SZ    PCI\VEN_10DE&DEV_2684
";
    let rows = parse_windows_reg_query(reg_out);
    assert_eq!(
        rows,
        vec![
            (r"PCI\VEN_1002&DEV_744C".to_string(), "RX".to_string()),
            (r"pci\ven_8086&dev_a780".to_string(), String::new()),
        ]
    );
    assert_eq!(
        vendors_from(&rows),
        BTreeSet::from([Vendor::Amd, Vendor::Intel])
    );
    assert_eq!(parse_windows_reg_query(""), Vec::<(String, String)>::new());
}

#[test]
fn test_registry_scan_stops_after_64_keys() {
    let mut reg_out = String::new();
    for i in 0..80 {
        reg_out.push_str(&format!(
            "HKEY_LOCAL_MACHINE\\SYSTEM\\CurrentControlSet\\Control\\Class\\{{4d36e968-e325-11ce-bfc1-08002be10318}}\\{i:04}\n    MatchingDeviceId    REG_SZ    PCI\\VEN_1002&DEV_{i:04}\n\n"
        ));
    }
    let rows = parse_windows_reg_query(&reg_out);
    assert_eq!(rows.len(), 64);
}

#[test]
fn test_nvidia_probe_needs_a_working_driver() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::linux_x64(tmp.path());
    let recorded = Arc::new(Mutex::new(Vec::<(PathBuf, Vec<String>, Duration)>::new()));
    let rec = Arc::clone(&recorded);
    host.which_map
        .insert("nvidia-smi".to_string(), PathBuf::from("/usr/bin/nvidia-smi"));
    host.cmd_handler = Some(Box::new(move |prog, args, _env, timeout| {
        rec.lock().unwrap().push((
            prog.to_path_buf(),
            args.iter().map(|s| s.to_string()).collect(),
            timeout,
        ));
        Ok(CommandOutput {
            status: 0,
            stdout: "RTX 5090\nRTX 4090\n".to_string(),
            stderr: String::new(),
        })
    }));
    assert_eq!(nvidia_gpu(&host), "RTX 5090");
    let calls = recorded.lock().unwrap();
    assert_eq!(calls[0].0, PathBuf::from("/usr/bin/nvidia-smi"));
    assert_eq!(calls[0].1, vec!["--query-gpu=name", "--format=csv,noheader"]);
    assert_eq!(calls[0].2, Duration::from_secs(5));
    drop(calls);

    // Non-zero exit code
    host.cmd_handler = Some(Box::new(|_, _, _, _| {
        Ok(CommandOutput {
            status: 9,
            stdout: "RTX 5090\n".to_string(),
            stderr: String::new(),
        })
    }));
    assert_eq!(nvidia_gpu(&host), "");

    // Empty stdout
    host.cmd_handler = Some(Box::new(|_, _, _, _| {
        Ok(CommandOutput {
            status: 0,
            stdout: "\n".to_string(),
            stderr: String::new(),
        })
    }));
    assert_eq!(nvidia_gpu(&host), "");

    // IO error & timeout
    host.cmd_handler = Some(Box::new(|_, _, _, _| {
        Err(io::Error::new(io::ErrorKind::TimedOut, "timeout"))
    }));
    assert_eq!(nvidia_gpu(&host), "");

    // WSL fallback path
    host.which_map.clear();
    host.cmd_handler = Some(Box::new(|prog, _, _, _| {
        assert_eq!(prog, Path::new(WSL_NVIDIA_SMI));
        Ok(CommandOutput {
            status: 0,
            stdout: "RTX 5090\n".to_string(),
            stderr: String::new(),
        })
    }));
    assert_eq!(nvidia_gpu(&host), "");
    host.files.insert(PathBuf::from(WSL_NVIDIA_SMI));
    assert_eq!(nvidia_gpu(&host), "RTX 5090");
}

#[test]
fn test_vulkan_loader_is_looked_up_per_system() {
    let tmp = TempDir::new().unwrap();
    let win_root = tmp.path().join("Windows");
    fs::create_dir_all(win_root.join("System32")).unwrap();

    let mut host = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm"));
    host.env
        .insert("SystemRoot".to_string(), win_root.to_string_lossy().into_owned());
    assert!(!vulkan_loader(&host, System::Windows));
    fs::write(win_root.join("System32").join("vulkan-1.dll"), b"").unwrap();
    assert!(vulkan_loader(&host, System::Windows));

    assert!(!vulkan_loader(&host, System::Macos));

    let mut linux_host = FakeHost::linux_x64(tmp.path());
    // Neither standard path nor ldconfig
    linux_host.linux_vulkan_lib = false;
    // Note: if the real machine has /usr/lib/x86_64-linux-gnu/libvulkan.so.1, FakeHost::path_exists
    // would check `path.exists()`. Override via a dedicated host for strict isolation:
    struct IsolatedLinuxHost {
        has_path: bool,
        has_lib: bool,
        http: FakeHttp,
    }
    impl EngineHost for IsolatedLinuxHost {
        fn system(&self) -> System { System::Linux }
        fn arch(&self) -> String { "x86_64".to_string() }
        fn which(&self, _: &str) -> Option<PathBuf> { None }
        fn file_exists(&self, _: &Path) -> bool { self.has_path }
        fn path_exists(&self, _: &Path) -> bool { self.has_path }
        fn env_var(&self, _: &str) -> Option<String> { None }
        fn run_command(&self, _: &Path, _: &[&str], _: &[(&str, &str)], _: Duration) -> io::Result<CommandOutput> {
            Err(io::Error::new(io::ErrorKind::NotFound, ""))
        }
        fn run_command_cancellable(&self, _: &Path, _: &[&str], _: &[(&str, &str)], _: Option<&CancelToken>) -> Result<i32, EngineError> {
            unreachable!()
        }
        fn linux_find_vulkan_library(&self) -> bool { self.has_lib }
        fn windows_display_adapters(&self) -> Vec<(String, String)> { Vec::new() }
        fn free_space(&self, _: &Path) -> io::Result<u64> { Ok(0) }
        fn http_client(&self) -> &dyn HttpClient { &self.http }
    }
    let mut iso = IsolatedLinuxHost { has_path: false, has_lib: false, http: FakeHttp::default() };
    assert!(!vulkan_loader(&iso, System::Linux));
    iso.has_lib = true;
    assert!(vulkan_loader(&iso, System::Linux));
    iso.has_lib = false;
    iso.has_path = true;
    assert!(vulkan_loader(&iso, System::Linux));
}

#[test]
fn test_detect_reports_unsupported_computers() {
    let tmp = TempDir::new().unwrap();
    let catalog = AssetCatalog::pinned();

    let host = FakeHost::new(System::Linux, "aarch64", tmp.path().join("drm"));
    let found = detect(&host);
    assert!(!found.supported);
    assert_eq!((found.backend.as_str(), found.system), ("", System::Linux));
    assert!(found.reason.contains("attach a running endpoint"));
    let err = install(&host, &catalog, tmp.path(), &InstallOptions::default(), |_| {}).unwrap_err();
    assert_eq!(err.to_string(), found.reason);
    assert!(host.http.calls().is_empty());

    let p = plan(&host, &catalog, tmp.path(), None).unwrap();
    assert!(!p.supported);
    assert_eq!(p.tag, "b12633");
    assert!(p.assets.is_empty());
    assert_eq!(p.download_bytes, 0);
    assert!(!p.engine_ready);

    let win_arm = FakeHost::new(System::Windows, "ARM64", tmp.path().join("drm"));
    assert!(!detect(&win_arm).supported);

    let mut mac_rosetta = FakeHost::new(System::Macos, "x86_64", tmp.path().join("drm"));
    mac_rosetta.cmd_handler = Some(Box::new(|prog, args, _, _| {
        assert_eq!(prog, Path::new("/usr/sbin/sysctl"));
        assert_eq!(args, &["-n", "hw.optional.arm64"]);
        Ok(CommandOutput {
            status: 0,
            stdout: "1\n".to_string(),
            stderr: String::new(),
        })
    }));
    let found = detect(&mac_rosetta);
    assert!(!found.supported);
    assert!(found.reason.contains("runs under Rosetta"));
    assert!(found.reason.contains("\"Launch Workbench.command\""));

    let mut mac_intel = FakeHost::new(System::Macos, "x86_64", tmp.path().join("drm"));
    mac_intel.cmd_handler = Some(Box::new(|_, _, _, _| {
        Ok(CommandOutput {
            status: 0,
            stdout: "0\n".to_string(),
            stderr: String::new(),
        })
    }));
    let found = detect(&mac_intel);
    assert!(!found.supported);
    assert!(found.reason.contains("need an Apple Silicon Mac"));
}

#[test]
fn test_detect_follows_the_gpu_on_each_system() {
    let tmp = TempDir::new().unwrap();

    let mac = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm"));
    let found = detect(&mac);
    assert!(found.supported);
    assert_eq!(found.system, System::Macos);
    assert_eq!(found.arch, "arm64");
    assert_eq!(found.backend, "metal");
    assert_eq!(found.vendor, "apple");
    assert_eq!(found.gpu, "Apple Silicon");
    assert_eq!(found.reason, "Apple Silicon detected, so the Metal build is used.");

    let mut linux_amd = FakeHost::linux_x64(tmp.path());
    linux_amd.add_linux_vendor("card0", "0x1002");
    linux_amd.linux_vulkan_lib = true;
    let found = detect(&linux_amd);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str(), found.arch.as_str()),
        ("vulkan", "amd", "AMD graphics card", "x86_64")
    );

    let rows = vec![
        (r"PCI\VEN_8086&DEV_A780".to_string(), "Intel UHD Graphics 770".to_string()),
        (r"PCI\VEN_1002&DEV_744C".to_string(), "AMD Radeon RX 7900 XTX".to_string()),
    ];
    let mut win_amd = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm2"));
    win_amd.windows_rows = rows.clone();
    win_amd.files.insert(PathBuf::from(r"C:\Windows\System32\vulkan-1.dll"));
    let found = detect(&win_amd);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str(), found.arch.as_str()),
        ("vulkan", "amd", "AMD Radeon RX 7900 XTX", "x86_64")
    );

    let mut win_nv = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm3"));
    win_nv.windows_rows = rows;
    win_nv.set_nvidia("RTX 5090", "", "");
    let found = detect(&win_nv);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str()),
        ("cuda", "nvidia", "RTX 5090")
    );

    let linux_cpu = FakeHost::new(System::Linux, "x86_64", tmp.path().join("drm_empty"));
    let found = detect(&linux_cpu);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str()),
        ("cpu", "", "")
    );
}

#[test]
fn test_detect_populates_gpu_description_for_every_vendor() {
    let tmp = TempDir::new().unwrap();

    // 1. Linux sysfs product_name is preferred when present.
    let mut linux_sysfs = FakeHost::new(System::Linux, "x86_64", tmp.path().join("drm_sysfs"));
    linux_sysfs.add_linux_vendor("card0", "0x1002");
    fs::write(
        linux_sysfs.drm_root.join("card0").join("device").join("product_name"),
        "AMD Radeon RX 7900 XTX\n",
    )
    .unwrap();
    linux_sysfs.linux_vulkan_lib = true;
    let found = detect(&linux_sysfs);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str()),
        ("vulkan", "amd", "AMD Radeon RX 7900 XTX")
    );

    // 2. Linux falls back to vulkaninfo --summary when sysfs has no card name, skipping llvmpipe.
    let mut linux_vk = FakeHost::new(System::Linux, "x86_64", tmp.path().join("drm_vk"));
    linux_vk.add_linux_vendor("card0", "0x1002");
    linux_vk.linux_vulkan_lib = true;
    linux_vk
        .which_map
        .insert("vulkaninfo".to_string(), PathBuf::from("/usr/bin/vulkaninfo"));
    linux_vk.cmd_handler = Some(Box::new(|prog, args, _env, _timeout| {
        assert_eq!(prog, Path::new("/usr/bin/vulkaninfo"));
        assert_eq!(args, &["--summary"]);
        Ok(CommandOutput {
            status: 0,
            stdout: "GPU0:\n\tdeviceName = llvmpipe (LLVM 19.1, 256 bits)\nGPU1:\n\tdeviceName = AMD Radeon RX 7800 XT (RADV NAVI32)\n"
                .to_string(),
            stderr: String::new(),
        })
    }));
    let found = detect(&linux_vk);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str()),
        ("vulkan", "amd", "AMD Radeon RX 7800 XT (RADV NAVI32)")
    );

    // 3. Fallback descriptions when neither sysfs nor vulkaninfo gives a name.
    for (label, hex, expected_vendor, expected_gpu) in [
        ("amd", "0x1002", "amd", "AMD graphics card"),
        ("intel", "0x8086", "intel", "Intel graphics"),
        ("nvidia", "0x10de", "nvidia", "NVIDIA graphics card"),
    ] {
        let mut host = FakeHost::new(System::Linux, "x86_64", tmp.path().join(format!("drm_{label}")));
        host.add_linux_vendor("card0", hex);
        host.linux_vulkan_lib = true;
        let found = detect(&host);
        assert_eq!(
            (found.vendor.as_str(), found.gpu.as_str()),
            (expected_vendor, expected_gpu),
            "case {label}"
        );
    }

    // 4. Windows adapter with empty DriverDesc also falls back to a vendor description.
    let mut win_empty_desc = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm_win"));
    win_empty_desc.windows_rows = vec![(r"PCI\VEN_1002&DEV_744C".to_string(), String::new())];
    win_empty_desc
        .files
        .insert(PathBuf::from(r"C:\Windows\System32\vulkan-1.dll"));
    let found = detect(&win_empty_desc);
    assert_eq!(
        (found.backend.as_str(), found.vendor.as_str(), found.gpu.as_str()),
        ("vulkan", "amd", "AMD graphics card")
    );
}

#[test]
fn test_explicit_backend_is_validated() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::linux_x64(tmp.path());
    host.add_linux_vendor("card0", "0x1002");
    host.linux_vulkan_lib = true;

    assert_eq!(
        resolve_backend(&host, None).unwrap(),
        (Backend::Vulkan, "AMD GPU detected, so the Vulkan build is used.".to_string())
    );
    assert_eq!(resolve_backend(&host, Some("auto")).unwrap().0, Backend::Vulkan);
    assert_eq!(resolve_backend(&host, Some("")).unwrap().0, Backend::Vulkan);
    assert_eq!(
        resolve_backend(&host, Some("vulkan")).unwrap(),
        (Backend::Vulkan, "The Vulkan build is used because you chose it.".to_string())
    );
    assert_eq!(resolve_backend(&host, Some("cpu")).unwrap().0, Backend::Cpu);

    for bad in ["metal", "CUDA", "cuda; rm", "bogus"] {
        let err = resolve_backend(&host, Some(bad)).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Choose auto, cuda, vulkan or cpu for the engine build."
        );
    }

    let mac = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm_mac"));
    assert_eq!(resolve_backend(&mac, Some("metal")).unwrap().0, Backend::Metal);
    let err = resolve_backend(&mac, Some("cuda")).unwrap_err();
    assert!(err.to_string().contains("Only the Metal build runs on this Mac"));
}

#[test]
fn test_strata_needs_cuda_and_git() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_git(true);
    assert_eq!(strata_choice(&host, Backend::Cuda, System::Linux, None), (true, vec![]));
    assert_eq!(strata_choice(&host, Backend::Cuda, System::Windows, Some(true)), (true, vec![]));
    assert_eq!(strata_choice(&host, Backend::Cuda, System::Linux, Some(false)), (false, vec![]));
    assert_eq!(strata_choice(&host, Backend::Metal, System::Macos, Some(true)), (false, vec![]));
    assert_eq!(strata_choice(&host, Backend::Vulkan, System::Linux, None), (false, vec![]));
    let (wanted, notes) = strata_choice(&host, Backend::Cpu, System::Windows, Some(true));
    assert!(!wanted);
    assert!(notes[0].contains("needs an NVIDIA GPU"));

    host.set_git(false);
    let (wanted, notes) = strata_choice(&host, Backend::Cuda, System::Linux, None);
    assert!(!wanted);
    assert!(notes[0].contains("Git is not installed"));
}

// ===========================================================================
// FetchTest (5 tests)
// ===========================================================================

#[test]
fn test_fetch_accepts_only_the_pinned_digest() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::linux_x64(tmp.path());
    let body: Vec<u8> = (0u8..=255).cycle().take(256 * 40).collect();
    let asset = llama_asset("llama-test.tar.gz", &body);

    host.http.push(FakeReply::ok(halves(&body)));
    let mut events = Vec::new();
    let path = fetch(&host, &asset, tmp.path(), |e| events.push(e), None, 2, 3).unwrap();
    assert_eq!(path, tmp.path().join("llama-test.tar.gz"));
    assert_eq!(fs::read(&path).unwrap(), body);

    let calls = host.http.calls();
    assert_eq!(
        calls[0].url,
        "https://github.com/ggml-org/llama.cpp/releases/download/b12633/llama-test.tar.gz"
    );
    assert_eq!(calls[0].timeout, Duration::from_secs(60));
    assert!(calls[0].headers.iter().all(|(k, _)| k != "Range"));

    let last = events.last().unwrap();
    assert_eq!(last.done, last.total);
    assert_eq!(last.job, "engine-install");
    assert_eq!(last.phase, "download");
    assert_eq!(last.asset.as_deref(), Some("llama-test.tar.gz"));
    assert_eq!(last.index, Some(2));
    assert_eq!(last.count, Some(3));
    assert_eq!(last.message, "Downloading llama-test.tar.gz (2 of 3)");
    assert!(serde_json::to_string(&events).is_ok());

    // Wrong digest, wrong size (+1), wrong size (-1)
    let wrong_cases = vec![
        Asset { sha256: "0".repeat(64), ..asset.clone() },
        Asset { size: asset.size + 1, ..asset.clone() },
        Asset { size: asset.size - 1, ..asset.clone() },
    ];
    for wrong in wrong_cases {
        let dir = TempDir::new().unwrap();
        let h = FakeHost::linux_x64(dir.path());
        // eva_catalog::fetch retries on short reads, so queue enough replies
        for _ in 0..4 {
            h.http.push(FakeReply::ok(halves(&body)));
        }
        let err = fetch(&h, &wrong, dir.path(), |_| {}, None, 1, 1).unwrap_err();
        assert!(err.to_string().contains("pinned SHA-256"), "got: {err}");
        assert!(!dir.path().join(&wrong.name).exists());
    }
}

#[test]
fn test_fetch_resumes_after_a_dropped_connection() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::linux_x64(tmp.path());
    let body: Vec<u8> = (0u8..=255).cycle().take(256 * 40).collect();
    let asset = llama_asset("llama-test.tar.gz", &body);
    let parts = halves(&body);

    host.http.push(FakeReply::drop_after(vec![parts[0].clone()], "dropped"));
    host.http
        .push(FakeReply::partial(parts[0].len(), vec![parts[1].clone()], body.len()));

    let path = fetch(&host, &asset, tmp.path(), |_| {}, None, 1, 1).unwrap();
    assert_eq!(fs::read(&path).unwrap(), body);

    let calls = host.http.calls();
    assert!(calls[0].headers.iter().all(|(k, _)| k != "Range"));
    assert!(calls[1]
        .headers
        .iter()
        .any(|(k, v)| k == "Range" && v == &format!("bytes={}-", parts[0].len())));
}

#[test]
fn test_fetch_starts_again_when_the_range_is_ignored() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::linux_x64(tmp.path());
    let body: Vec<u8> = (0u8..=255).cycle().take(256 * 40).collect();
    let asset = llama_asset("llama-test.tar.gz", &body);
    let parts = halves(&body);

    host.http.push(FakeReply::transport_err("refused"));
    host.http.push(FakeReply::drop_after(vec![parts[0].clone()], "stalled"));
    host.http.push(FakeReply::ok(halves(&body))); // 200 ignores Range

    let path = fetch(&host, &asset, tmp.path(), |_| {}, None, 1, 1).unwrap();
    assert_eq!(fs::read(&path).unwrap(), body);

    let calls = host.http.calls();
    assert_eq!(calls.len(), 3);
    assert!(calls[2]
        .headers
        .iter()
        .any(|(k, v)| k == "Range" && v == &format!("bytes={}-", parts[0].len())));
}

#[test]
fn test_fetch_gives_up_with_a_sentence() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::linux_x64(tmp.path());
    let body: Vec<u8> = (0u8..=255).cycle().take(256 * 40).collect();
    let asset = llama_asset("llama-test.tar.gz", &body);

    host.http.push(FakeReply::status(404));
    let err = fetch(&host, &asset, tmp.path(), |_| {}, None, 1, 1).unwrap_err();
    assert_eq!(
        err.to_string(),
        "GitHub did not serve llama-test.tar.gz (HTTP 404); try engine setup again later."
    );
    assert_eq!(host.http.calls().len(), 1);

    let host2 = FakeHost::linux_x64(tmp.path());
    for _ in 0..4 {
        host2.http.push(FakeReply::transport_err("offline"));
    }
    let err = fetch(&host2, &asset, tmp.path(), |_| {}, None, 1, 1).unwrap_err();
    assert!(err.to_string().contains("Could not download llama-test.tar.gz"));
    assert_eq!(host2.http.calls().len(), 4);
}

#[test]
fn test_fetch_stops_on_cancel() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::linux_x64(tmp.path());
    let body: Vec<u8> = (0u8..=255).cycle().take(256 * 40).collect();
    let asset = llama_asset("llama-test.tar.gz", &body);

    let token = CancelToken::new();
    token.cancel();
    let err = fetch(&host, &asset, tmp.path(), |_| {}, Some(token), 1, 1).unwrap_err();
    assert_eq!(err, EngineError::Cancelled);
    assert_eq!(err.to_string(), "Engine setup was cancelled.");
    assert!(host.http.calls().is_empty());

    let token2 = CancelToken::new();
    let cancel_trigger = token2.clone();
    host.http.push(FakeReply::with_between(halves(&body), move || {
        cancel_trigger.cancel();
    }));
    let err = fetch(&host, &asset, tmp.path(), |_| {}, Some(token2), 1, 1).unwrap_err();
    assert_eq!(err, EngineError::Cancelled);
    assert_eq!(host.http.calls().len(), 1);
    let partial = tmp.path().join("llama-test.tar.gz.part");
    assert!(fs::metadata(&partial).unwrap().len() < body.len() as u64);
}

// ===========================================================================
// InstallTest (17 tests)
// ===========================================================================

fn setup_linux_cpu(tmp: &Path) -> (FakeHost, AssetCatalog, Asset, Vec<u8>) {
    let body = tarball(&[("llama-test/llama-server", b"#!/bin/sh\n")]);
    let asset = llama_asset("llama-test-bin-ubuntu-x64.tar.gz", &body);
    let host = FakeHost::linux_x64(tmp);
    let mut catalog = AssetCatalog::pinned();
    catalog
        .llama
        .insert((System::Linux, Backend::Cpu), vec![asset.clone()]);
    (host, catalog, asset, body)
}

#[test]
fn test_install_unpacks_and_marks() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (host, catalog, asset, body) = setup_linux_cpu(tmp.path());
    host.http.push(FakeReply::ok(halves(&body)));

    let mut events = Vec::new();
    let result = install(&host, &catalog, &data, &InstallOptions::default(), |e| {
        events.push(e)
    })
    .unwrap();

    let folder = data.join("runtime").join(LLAMA_TARGET);
    assert_eq!(
        fs::read(folder.join("llama-test").join("llama-server")).unwrap(),
        b"#!/bin/sh\n"
    );
    assert_eq!(
        fs::read_to_string(folder.join(format!("{}.installed", asset.name))).unwrap(),
        format!("sha256:{}", asset.sha256)
    );
    assert_eq!(result.backend, "cpu");
    assert_eq!(result.channel, "Tested");
    assert_eq!(result.installed, vec![asset.name.clone()]);
    assert!(result.skipped.is_empty());
    assert!(!result.strata);
    assert!(result.notes.is_empty());

    let non_dl: Vec<&str> = events
        .iter()
        .filter(|e| e.phase != "download")
        .map(|e| e.phase.as_str())
        .collect();
    assert_eq!(non_dl, vec!["detect", "extract", "done"]);
    assert!(events.iter().all(|e| e.job == "engine-install"));
    assert_eq!(events[0].backend.as_deref(), Some("cpu"));
    assert_eq!(
        events[0].message,
        "No supported GPU was detected, so the CPU build is used."
    );
    assert_eq!(events.last().unwrap().message, "The llama.cpp CPU build is ready.");
    assert!(serde_json::to_string(&events).is_ok());
    assert!(scratch_dirs(&data).is_empty());
    assert_eq!(installed_backend(&host, &catalog, &data), "cpu");

    let again = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert!(again.installed.is_empty());
    assert_eq!(again.skipped, vec![asset.name]);
    assert_eq!(host.http.calls().len(), 1);
}

#[test]
fn test_install_unpacks_a_windows_zip() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let body = zipped(&[("llama-server.exe", b"MZ"), ("llama.dll", b"MZ")]);
    let asset = llama_asset("llama-test-bin-win-vulkan-x64.zip", &body);

    let mut host = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm"));
    host.windows_rows = vec![(
        r"PCI\VEN_1002&DEV_744C".to_string(),
        "AMD Radeon RX 7900 XTX".to_string(),
    )];
    host.files
        .insert(PathBuf::from(r"C:\Windows\System32\vulkan-1.dll"));
    host.http.push(FakeReply::ok_bytes(&body));

    let mut catalog = AssetCatalog::pinned();
    catalog
        .llama
        .insert((System::Windows, Backend::Vulkan), vec![asset]);

    let result = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    let folder = data.join("runtime").join(LLAMA_TARGET);
    assert_eq!(result.backend, "vulkan");
    assert!(folder.join("llama-server.exe").is_file());
    assert_eq!(installed_backend(&host, &catalog, &data), "vulkan");
}

#[test]
fn test_install_replaces_another_build() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (host, catalog, asset, body) = setup_linux_cpu(tmp.path());
    let folder = other_build(&data);
    host.http.push(FakeReply::ok_bytes(&body));

    let result = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert_eq!(result.installed, vec![asset.name.clone()]);
    let mut names: Vec<String> = fs::read_dir(&folder)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, vec!["llama-test".to_string(), format!("{}.installed", asset.name)]);
}

#[test]
fn test_install_repairs_a_tampered_or_unfinished_folder() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (host, catalog, asset, body) = setup_linux_cpu(tmp.path());
    let folder = data.join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(&folder).unwrap();
    assert!(!needs_clear(&folder, std::slice::from_ref(&asset)));

    fs::write(folder.join("half-unpacked"), "partial").unwrap();
    assert!(needs_clear(&folder, std::slice::from_ref(&asset)));

    host.http.push(FakeReply::ok_bytes(&body));
    install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert!(!folder.join("half-unpacked").exists());
    assert!(!needs_clear(&folder, std::slice::from_ref(&asset)));

    fs::write(
        folder.join(format!("{}.installed", asset.name)),
        format!("sha256:{}", "f".repeat(64)),
    )
    .unwrap();
    fs::write(folder.join("planted"), "x").unwrap();
    assert!(needs_clear(&folder, std::slice::from_ref(&asset)));

    host.http.push(FakeReply::ok_bytes(&body));
    let result = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert_eq!(result.installed, vec![asset.name.clone()]);
    assert!(!folder.join("planted").exists());
    assert!(complete(&folder, &[asset]));
}

#[test]
fn test_install_restores_a_deleted_engine_program() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (mut host, catalog, asset, body) = setup_linux_cpu(tmp.path());
    host.http.push(FakeReply::ok_bytes(&body));
    host.http.push(FakeReply::ok_bytes(&body));

    install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    let folder = data.join("runtime").join(LLAMA_TARGET);
    assert!(!gutted(&host, &folder, std::slice::from_ref(&asset)));

    fs::remove_file(folder.join("llama-test").join("llama-server")).unwrap();
    fs::create_dir_all(folder.join("docs").join("llama-server")).unwrap();
    assert!(gutted(&host, &folder, std::slice::from_ref(&asset)));

    host.server_running = true;
    let err = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap_err();
    assert!(err.to_string().contains("Stop server"));

    host.server_running = false;
    let result = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert_eq!(result.installed, vec![asset.name.clone()]);
    assert!(result.skipped.is_empty());
    assert_eq!(host.http.calls().len(), 2);
    assert!(folder.join("llama-test").join("llama-server").is_file());
    assert!(!folder.join("docs").exists());
    assert!(!gutted(&host, &folder, std::slice::from_ref(&asset)));
    assert!(!gutted(&host, &data.join("nowhere"), &[asset]));
}

#[test]
fn test_engine_program_name_follows_the_system() {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("runtime").join(STRATA_TARGET);
    fs::create_dir_all(folder.join("bin")).unwrap();

    for (sys, program, other) in [
        (System::Windows, "strata-inkling.exe", "strata-inkling"),
        (System::Linux, "strata-inkling", "strata-inkling.exe"),
    ] {
        let host = FakeHost::new(sys, "x86_64", tmp.path().join("drm"));
        let asset = pinned_strata(sys).unwrap().to_asset();
        fs::write(
            folder.join(format!("{}.installed", asset.name)),
            format!("sha256:{}", asset.sha256),
        )
        .unwrap();
        fs::write(folder.join("bin").join(other), "for another system").unwrap();
        assert!(gutted(&host, &folder, std::slice::from_ref(&asset)));
        fs::remove_file(folder.join("bin").join(other)).unwrap();
        fs::write(folder.join("bin").join(program), "server").unwrap();
        assert!(!gutted(&host, &folder, std::slice::from_ref(&asset)));
        fs::remove_file(folder.join("bin").join(program)).unwrap();
    }

    let pair: Vec<Asset> = pinned_llama(System::Windows, Backend::Cuda)
        .iter()
        .map(|a| a.to_asset())
        .collect();
    let llama_folder = tmp.path().join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(&llama_folder).unwrap();
    let libs_marker = llama_folder.join(format!("{}.installed", pair[1].name));
    fs::write(&libs_marker, format!("sha256:{}", pair[1].sha256)).unwrap();

    let win_host = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm"));
    assert!(!gutted(&win_host, &llama_folder, &pair));
    fs::remove_file(&libs_marker).unwrap();
    fs::write(
        llama_folder.join(format!("{}.installed", pair[0].name)),
        format!("sha256:{}", pair[0].sha256),
    )
    .unwrap();
    assert!(gutted(&win_host, &llama_folder, &pair));
    fs::write(llama_folder.join("llama-server.exe"), b"MZ").unwrap();
    assert!(!gutted(&win_host, &llama_folder, &pair));
}

#[test]
fn test_install_keeps_engine_when_cancelled() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (host, catalog, asset, body) = setup_linux_cpu(tmp.path());
    let folder = other_build(&data);

    let token = CancelToken::new();
    let trigger = token.clone();
    host.http.push(FakeReply::with_between(halves(&body), move || {
        trigger.cancel();
    }));

    let opts = InstallOptions {
        cancel: Some(token),
        ..Default::default()
    };
    let err = install(&host, &catalog, &data, &opts, |_| {}).unwrap_err();
    assert_eq!(err, EngineError::Cancelled);
    assert_eq!(
        fs::read_to_string(folder.join("old").join("llama-server")).unwrap(),
        "old engine"
    );
    assert!(folder.join("llama-old.tar.gz.installed").is_file());
    assert!(!folder.join(format!("{}.installed", asset.name)).exists());
    assert!(scratch_dirs(&data).is_empty());
}

#[test]
fn test_cancel_after_the_last_download_changes_nothing() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (host, catalog, _asset, body) = setup_linux_cpu(tmp.path());
    let folder = other_build(&data);

    let token = CancelToken::new();
    let trigger = token.clone();
    host.http.push(FakeReply::ok_bytes(&body));

    let opts = InstallOptions {
        cancel: Some(token),
        ..Default::default()
    };
    let err = install(&host, &catalog, &data, &opts, |ev| {
        if ev.phase == "download" && ev.done == ev.total {
            trigger.cancel();
        }
    })
    .unwrap_err();
    assert_eq!(err, EngineError::Cancelled);
    assert!(folder.join("old").join("llama-server").is_file());
    assert!(!folder.join("llama-test").exists());
}

#[test]
fn test_failed_download_keeps_the_installed_engine() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (host, catalog, _asset, _body) = setup_linux_cpu(tmp.path());
    let folder = other_build(&data);
    for _ in 0..4 {
        host.http.push(FakeReply::ok_bytes(b"not the pinned bytes"));
    }

    let err = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap_err();
    assert!(err.to_string().contains("pinned SHA-256"), "got: {err}");
    assert!(folder.join("old").join("llama-server").is_file());
    assert!(scratch_dirs(&data).is_empty());
}

#[test]
fn test_install_refuses_to_replace_a_running_engine() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (mut host, catalog, _asset, _body) = setup_linux_cpu(tmp.path());
    other_build(&data);
    host.server_running = true;

    let err = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap_err();
    assert!(err.to_string().contains("Stop server"));
    assert!(host.http.calls().is_empty());
}

#[test]
fn test_install_reports_low_disk_space() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let mut host = FakeHost::linux_x64(tmp.path());
    host.free_bytes = 1_000_000;
    let catalog = AssetCatalog::pinned();

    let err = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("free"), "got: {msg}");
    assert!(msg.contains("0.1 GB"), "got: {msg}");
    assert!(host.http.calls().is_empty());
}

#[test]
fn test_only_one_engine_setup_runs_at_a_time() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let (host, catalog, _asset, _body) = setup_linux_cpu(tmp.path());

    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join("engines.lock"))
        .unwrap();
    lock_file.try_lock().unwrap();

    let opts = InstallOptions {
        lock_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    let err = install(&host, &catalog, &data, &opts, |_| {}).unwrap_err();
    assert_eq!(err, EngineError::Locked);
    assert!(err.to_string().contains("already running"));
    assert!(host.http.calls().is_empty());
}

#[test]
fn test_a_second_setup_leaves_the_first_one_alone() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let scratch = data.join("engine-abcd1234");
    fs::create_dir_all(&scratch).unwrap();
    let (host, catalog, _asset, _body) = setup_linux_cpu(tmp.path());

    let lock_file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join("engines.lock"))
        .unwrap();
    lock_file.try_lock().unwrap();

    let opts = InstallOptions {
        lock_timeout: Duration::from_millis(50),
        ..Default::default()
    };
    let err = install(&host, &catalog, &data, &opts, |_| {}).unwrap_err();
    assert!(err.to_string().contains("already running"));
    assert!(scratch.is_dir());
    assert!(host.http.calls().is_empty());
}

#[test]
fn test_scratch_left_by_a_killed_setup_is_removed() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let (host, catalog, asset, body) = setup_linux_cpu(tmp.path());

    let stale = data.join("engine-ab12_cd3");
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join(&asset.name), b"half a download").unwrap();

    let kept = [
        data.join("engine-room"),
        data.join("engine-ABCD1234"),
        data.join("engines"),
    ];
    for folder in &kept {
        fs::create_dir_all(folder).unwrap();
    }
    let note = data.join("engine-notes123");
    fs::write(&note, "a file, not a scratch folder").unwrap();
    fs::write(kept[0].join("plans.txt"), "keep").unwrap();

    #[cfg(unix)]
    let link = {
        let l = data.join("engine-link1234");
        std::os::unix::fs::symlink(&kept[0], &l).unwrap();
        Some(l)
    };
    #[cfg(not(unix))]
    let link: Option<PathBuf> = None;

    host.http.push(FakeReply::ok_bytes(&body));
    install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();

    assert!(!stale.exists());
    assert!(kept.iter().all(|f| f.is_dir()));
    assert!(note.is_file());
    assert!(kept[0].join("plans.txt").is_file());
    if let Some(l) = link {
        assert!(l.symlink_metadata().unwrap().file_type().is_symlink());
    }
}

#[test]
fn test_unpack_failures_are_sentences() {
    let tmp = TempDir::new().unwrap();
    let folder = tmp.path().join("engine");

    // Truncated tar.gz, corrupt zip, corrupt tar.gz, and path traversal tar.gz
    let cut_tar = {
        let full = tarball(&[("llama/llama-server", &vec![b'x'; 4096])]);
        full[..60.min(full.len())].to_vec()
    };
    // Build a raw tar with `../escape.txt` by writing a valid header manually
    let escape_tar = build_raw_tar_gz("../escape.txt", b"x", tar::EntryType::Regular, None);

    for (name, body) in [
        ("llama-bad.tar.gz", b"not a tarball".to_vec()),
        ("llama-bad.zip", b"not a zip file".to_vec()),
        ("llama-cut.tar.gz", cut_tar),
        ("llama-escape.tar.gz", escape_tar),
    ] {
        let archive = tmp.path().join(name);
        fs::write(&archive, &body).unwrap();
        let err = unpack(&archive, &folder).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "{name} is not an archive that can be unpacked safely and was not installed; report this before trying again."
            )
        );
    }
    assert!(!tmp.path().join("escape.txt").exists());

    // Valid tar.gz and zip unpack cleanly
    for (name, body) in [
        ("llama-ok.tar.gz", tarball(&[("a", b"x")])),
        ("llama-ok.zip", zipped(&[("a", b"x")])),
    ] {
        let archive = tmp.path().join(name);
        fs::write(&archive, &body).unwrap();
        unpack(&archive, &folder).unwrap();
        assert_eq!(fs::read(folder.join("a")).unwrap(), b"x");
    }
}

#[test]
fn test_moving_retries_only_on_windows() {
    let tmp = TempDir::new().unwrap();
    let mut win_host = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm"));
    let attempts = Arc::new(Mutex::new(0usize));
    let att = Arc::clone(&attempts);
    win_host.replace_handler = Some(Box::new(move |_, _| {
        let mut n = att.lock().unwrap();
        *n += 1;
        if *n < 3 {
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"))
        } else {
            Ok(())
        }
    }));
    move_into_place(&win_host, Path::new("a"), Path::new("b")).unwrap();
    assert_eq!(*attempts.lock().unwrap(), 3);
    assert_eq!(win_host.sleeps.lock().unwrap().len(), 2);

    // Always busy -> 11 attempts on Windows
    let attempts2 = Arc::new(Mutex::new(0usize));
    let att2 = Arc::clone(&attempts2);
    win_host.replace_handler = Some(Box::new(move |_, _| {
        *att2.lock().unwrap() += 1;
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"))
    }));
    let err = move_into_place(&win_host, &tmp.path().join("Strata"), &tmp.path().join("there"))
        .unwrap_err();
    assert_eq!(*attempts2.lock().unwrap(), 11);
    assert!(err.to_string().contains("Could not move Strata into place"));

    // Linux: 1 attempt, no sleep
    let mut linux_host = FakeHost::linux_x64(tmp.path());
    let attempts3 = Arc::new(Mutex::new(0usize));
    let att3 = Arc::clone(&attempts3);
    linux_host.replace_handler = Some(Box::new(move |_, _| {
        *att3.lock().unwrap() += 1;
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"))
    }));
    assert!(move_into_place(&linux_host, Path::new("a"), Path::new("b")).is_err());
    assert_eq!(*attempts3.lock().unwrap(), 1);
    assert!(linux_host.sleeps.lock().unwrap().is_empty());
}

#[test]
fn test_clearing_a_busy_folder_is_a_sentence() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::linux_x64(tmp.path());
    host.remove_handler = Some(Box::new(|_| {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, "in use"))
    }));
    let err = clear(&host, &tmp.path().join("runtime")).unwrap_err();
    assert!(err.to_string().contains("press Stop server"));
}

// ===========================================================================
// StrataTest (8 tests)
// ===========================================================================

fn setup_cuda_strata(tmp: &Path) -> (FakeHost, AssetCatalog, Vec<Asset>, Vec<Vec<u8>>) {
    let llama = tarball(&[("llama-test/llama-server", b"engine")]);
    let libs = tarball(&[("cudart-test/libcublas.so.13", b"library")]);
    let strata = tarball(&[("strata-inkling", b"server")]);
    let assets = vec![
        llama_asset("llama-test-bin-ubuntu-cuda-13.5-x64.tar.gz", &llama),
        llama_asset("cudart-llama-test-bin-ubuntu-cuda-13.5-x64.tar.gz", &libs),
        asset_for(
            "strata-inkling-test-linux-x86_64-cuda-cuda13.tar.gz",
            &strata,
            STRATA_REPO,
            "v0.2.19",
            STRATA_TARGET,
        ),
    ];
    let mut host = FakeHost::linux_x64(tmp);
    host.set_nvidia("RTX 5090", "12.0\n", "CUDA Version: 13.0");
    host.add_linux_vendor("card0", "0x10de");
    let mut catalog = AssetCatalog::pinned();
    catalog
        .llama
        .insert((System::Linux, Backend::Cuda), assets[..2].to_vec());
    catalog.strata.insert(System::Linux, assets[2].clone());
    (host, catalog, assets, vec![llama, libs, strata])
}

#[test]
fn test_strata_skipped_without_git() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (mut host, catalog, assets, bodies) = setup_cuda_strata(tmp.path());
    host.set_git(false);
    host.http.push(FakeReply::ok_bytes(&bodies[0]));
    host.http.push(FakeReply::ok_bytes(&bodies[1]));

    let result = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert_eq!(result.backend, "cuda");
    assert_eq!(result.installed, vec![assets[0].name.clone(), assets[1].name.clone()]);
    assert!(!result.strata);
    assert_eq!(
        result.notes,
        vec!["Strata was skipped because Git is not installed; install Git and run engine setup again to add Strata."]
    );
    assert_eq!(host.http.calls().len(), 2);
    assert!(host.http.calls().iter().all(|c| !c.url.to_lowercase().contains("strata")));
    assert!(!data.join("runtime").join(STRATA_TARGET).exists());
    assert_eq!(installed_backend(&host, &catalog, &data), "cuda");
}

#[test]
fn test_cuda_install_adds_strata_and_its_source() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (mut host, catalog, assets, bodies) = setup_cuda_strata(tmp.path());
    host.set_git(true);
    let cloned = host.install_fake_git(PINNED_COMMIT, "");
    for b in &bodies {
        host.http.push(FakeReply::ok_bytes(b));
    }

    let mut events = Vec::new();
    let result = install(&host, &catalog, &data, &InstallOptions::default(), |e| {
        events.push(e)
    })
    .unwrap();
    let again = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();

    assert!(result.strata);
    assert_eq!(
        result.installed,
        assets.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
    );
    assert!(host.http.calls()[2]
        .url
        .contains(&format!("/Niko1221/Strata/releases/download/v0.2.19/{}", assets[2].name)));
    assert!(data.join("runtime").join(STRATA_TARGET).join("strata-inkling").is_file());
    assert_eq!(
        fs::read_to_string(data.join("Strata").join("server.py")).unwrap(),
        "v0.2.19"
    );
    assert!(events.iter().any(|e| e.phase == "source"));
    let dl: Vec<&ProgressEvent> = events.iter().filter(|e| e.phase == "download").collect();
    assert_eq!((dl.last().unwrap().index, dl.last().unwrap().count), (Some(3), Some(3)));
    assert_eq!(
        again.skipped,
        assets.iter().map(|a| a.name.clone()).collect::<Vec<_>>()
    );
    assert_eq!(cloned.lock().unwrap().len(), 1);
    assert_eq!(host.http.calls().len(), 3);

    let declined = install(
        &host,
        &catalog,
        &data,
        &InstallOptions {
            strata: Some(false),
            ..Default::default()
        },
        |_| {},
    )
    .unwrap();
    assert!(!declined.strata);
    assert_eq!(
        declined.skipped,
        assets[..2].iter().map(|a| a.name.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn test_bad_strata_source_leaves_llama_installed() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let (mut host, catalog, _assets, bodies) = setup_cuda_strata(tmp.path());
    host.set_git(true);
    host.install_fake_git(&"a".repeat(40), "");
    for b in &bodies {
        host.http.push(FakeReply::ok_bytes(b));
    }

    let err = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap_err();
    assert!(err.to_string().contains("pinned commit"));
    assert!(!data.join("Strata").exists());
    assert_eq!(installed_backend(&host, &catalog, &data), "cuda");
    assert!(scratch_dirs(&data).is_empty());
}

#[test]
fn test_strata_source_is_checked_before_it_is_placed() {
    let tmp = TempDir::new().unwrap();
    let checkout = tmp.path().join("Strata");
    let scratch = tmp.path().join("scratch");
    fs::create_dir_all(&scratch).unwrap();

    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_git(true);
    host.install_fake_git(&"a".repeat(40), "");

    let mut events = Vec::new();
    let err = strata_source(
        &host,
        &checkout,
        "v0.2.19",
        Some(PINNED_COMMIT),
        &scratch,
        |e| events.push(e),
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("did not match its pinned commit"));
    assert!(!checkout.exists());
    assert_eq!(events[0].phase, "source");

    fs::remove_dir_all(scratch.join("Strata")).unwrap();
    host.install_fake_git("", "");
    assert!(strata_source(&host, &checkout, "v0.2.19", None, &scratch, |_| {}, None).is_err());
    assert!(!checkout.exists());

    fs::remove_dir_all(scratch.join("Strata")).unwrap();
    let cloned = host.install_fake_git(PINNED_COMMIT, "");
    let rev = strata_source(
        &host,
        &checkout,
        "v0.2.19",
        Some(PINNED_COMMIT),
        &scratch,
        |_| {},
        None,
    )
    .unwrap();
    assert_eq!(rev, PINNED_COMMIT);
    assert!(checkout.join(".git").is_dir());
    assert!(!scratch.join("Strata").exists());
    assert_eq!(cloned.lock().unwrap().len(), 1);

    // Second call reuses existing checkout without cloning again
    let rev2 = strata_source(
        &host,
        &checkout,
        "v0.2.19",
        Some(PINNED_COMMIT),
        &scratch,
        |_| {},
        None,
    )
    .unwrap();
    assert_eq!(rev2, PINNED_COMMIT);
    assert_eq!(cloned.lock().unwrap().len(), 1);
}

#[test]
fn test_stale_strata_checkout_is_replaced() {
    let tmp = TempDir::new().unwrap();
    let checkout = tmp.path().join("Strata");
    let scratch = tmp.path().join("scratch");
    fs::create_dir_all(checkout.join(".git")).unwrap();
    fs::write(checkout.join("old.txt"), "left by a failed check").unwrap();
    fs::create_dir_all(&scratch).unwrap();

    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_git(true);
    let cloned = host.install_fake_git(PINNED_COMMIT, &"b".repeat(40));

    let rev = strata_source(&host, &checkout, "v0.2.19", None, &scratch, |_| {}, None).unwrap();
    assert_eq!(rev, "b".repeat(40));
    assert!(cloned.lock().unwrap().is_empty());

    let rev2 = strata_source(
        &host,
        &checkout,
        "v0.2.19",
        Some(PINNED_COMMIT),
        &scratch,
        |_| {},
        None,
    )
    .unwrap();
    assert_eq!(rev2, PINNED_COMMIT);
    assert!(checkout.join("server.py").is_file());
    assert!(!checkout.join("old.txt").exists());
    assert!(scratch.join("stale-source").join("old.txt").is_file());
}

#[test]
fn test_broken_checkout_without_git_metadata_is_replaced() {
    let tmp = TempDir::new().unwrap();
    let checkout = tmp.path().join("Strata");
    let scratch = tmp.path().join("scratch");
    fs::create_dir_all(&checkout).unwrap();
    fs::write(checkout.join("partial.txt"), "interrupted clone").unwrap();
    fs::create_dir_all(&scratch).unwrap();

    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_git(true);
    host.install_fake_git(PINNED_COMMIT, "");

    strata_source(
        &host,
        &checkout,
        "v0.2.19",
        Some(PINNED_COMMIT),
        &scratch,
        |_| {},
        None,
    )
    .unwrap();
    assert!(!checkout.join("partial.txt").exists());
    assert!(checkout.join("server.py").is_file());
}

#[test]
fn test_revision_never_reads_a_parent_repository() {
    let tmp = TempDir::new().unwrap();
    let checkout = tmp.path().join("Strata");
    fs::create_dir_all(&checkout).unwrap();

    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_git(true);
    let called = Arc::new(Mutex::new(Vec::<(Vec<String>, Vec<(String, String)>, Duration)>::new()));
    let called_ref = Arc::clone(&called);
    host.cmd_handler = Some(Box::new(move |_prog, args, env, timeout| {
        called_ref.lock().unwrap().push((
            args.iter().map(|s| s.to_string()).collect(),
            env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            timeout,
        ));
        Ok(CommandOutput {
            status: 0,
            stdout: format!("{PINNED_COMMIT}\n"),
            stderr: String::new(),
        })
    }));

    assert_eq!(revision(&host, &checkout), "");
    assert!(called.lock().unwrap().is_empty());

    fs::create_dir_all(checkout.join(".git")).unwrap();
    assert_eq!(revision(&host, &checkout), PINNED_COMMIT);
    let c = called.lock().unwrap();
    assert_eq!(
        c[0].0,
        vec!["-C", &checkout.to_string_lossy(), "rev-parse", "HEAD"]
    );
    assert!(c[0]
        .1
        .iter()
        .any(|(k, v)| k == "GIT_CEILING_DIRECTORIES" && v == &tmp.path().to_string_lossy()));
    assert_eq!(c[0].2, Duration::from_secs(30));
    drop(c);

    host.cmd_handler = Some(Box::new(|_, _, _, _| {
        Ok(CommandOutput {
            status: 128,
            stdout: String::new(),
            stderr: String::new(),
        })
    }));
    assert_eq!(revision(&host, &checkout), "");
}

#[test]
fn test_clone_runs_git_without_a_shell_and_can_be_cancelled() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("scratch").join("Strata");
    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_git(true);

    let recorded = Arc::new(Mutex::new(Vec::<(PathBuf, Vec<String>, Vec<(String, String)>)>::new()));
    let rec = Arc::clone(&recorded);
    host.cancellable_handler = Some(Box::new(move |prog, args, env, _cancel| {
        rec.lock().unwrap().push((
            prog.to_path_buf(),
            args.iter().map(|s| s.to_string()).collect(),
            env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
        ));
        Ok(0)
    }));

    git_clone(&host, "v0.2.19", &dest, None).unwrap();
    let r = recorded.lock().unwrap();
    assert_eq!(r[0].0, PathBuf::from("/usr/bin/git"));
    assert_eq!(
        r[0].1,
        vec![
            "clone",
            "--quiet",
            "--depth",
            "1",
            "--branch",
            "v0.2.19",
            "https://github.com/Niko1221/Strata.git",
            &dest.to_string_lossy(),
        ]
    );
    assert!(r[0]
        .2
        .iter()
        .any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v == "0"));
    drop(r);

    host.cancellable_handler = Some(Box::new(|_, _, _, _| Ok(128)));
    let err = git_clone(&host, "v0.2.19", &dest, None).unwrap_err();
    assert!(err.to_string().contains("Git could not fetch the Strata"));

    let token = CancelToken::new();
    token.cancel();
    host.cancellable_handler = Some(Box::new(|_, _, _, cancel| {
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(EngineError::Cancelled);
        }
        Ok(0)
    }));
    assert_eq!(
        git_clone(&host, "v0.2.19", &dest, Some(&token)).unwrap_err(),
        EngineError::Cancelled
    );
}

// ===========================================================================
// UpdateTest (7 tests)
// ===========================================================================

fn make_release(tag: &str, names: &[&str], draft: bool, prerelease: bool) -> Value {
    let assets: Vec<Value> = names
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "digest": format!("sha256:{}", "ab".repeat(32)),
                "size": 1234
            })
        })
        .collect();
    json!({
        "tag_name": tag,
        "draft": draft,
        "prerelease": prerelease,
        "assets": assets,
    })
}

#[test]
fn test_update_picks_assets_for_the_build() {
    let linux = [
        "llama-b9-bin-ubuntu-cuda-12.8-x64.tar.gz",
        "llama-b9-bin-ubuntu-cuda-13.5-x64.tar.gz",
        "llama-b9-bin-ubuntu-cuda-13.10-x64.tar.gz",
        "llama-b9-bin-ubuntu-cuda-13.10-arm64.tar.gz",
        "cudart-llama-b9-bin-ubuntu-cuda-13.5-x64.tar.gz",
        "cudart-llama-b9-bin-ubuntu-cuda-13.10-x64.tar.gz",
        "llama-b9-bin-ubuntu-vulkan-x64.tar.gz",
        "llama-b9-bin-ubuntu-x64.tar.gz",
    ];
    let windows = [
        "llama-b9-bin-win-cuda-13.5-x64.zip",
        "llama-b9-bin-win-cuda-13.10-x64.zip",
        "cudart-llama-bin-win-cuda-13.5-x64.zip",
        "cudart-llama-bin-win-cuda-13.10-x64.zip",
        "llama-b9-bin-win-vulkan-x64.zip",
        "llama-b9-bin-win-cpu-x64.zip",
    ];

    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Cuda, System::Linux, &linux),
        vec![
            "llama-b9-bin-ubuntu-cuda-13.10-x64.tar.gz",
            "cudart-llama-b9-bin-ubuntu-cuda-13.10-x64.tar.gz",
        ]
    );
    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Cuda, System::Windows, &windows),
        vec![
            "llama-b9-bin-win-cuda-13.10-x64.zip",
            "cudart-llama-bin-win-cuda-13.10-x64.zip",
        ]
    );
    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Vulkan, System::Linux, &linux),
        vec!["llama-b9-bin-ubuntu-vulkan-x64.tar.gz"]
    );
    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Cpu, System::Linux, &linux),
        vec!["llama-b9-bin-ubuntu-x64.tar.gz"]
    );
    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Vulkan, System::Windows, &windows),
        vec!["llama-b9-bin-win-vulkan-x64.zip"]
    );
    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Cpu, System::Windows, &windows),
        vec!["llama-b9-bin-win-cpu-x64.zip"]
    );
    assert_eq!(
        pick(LLAMA_REPO, "b9", Backend::Metal, System::Macos, &["llama-b9-bin-macos-arm64.tar.gz"]),
        vec!["llama-b9-bin-macos-arm64.tar.gz"]
    );
    assert!(pick(LLAMA_REPO, "b9", Backend::Cuda, System::Linux, &linux[..4]).is_empty());
    assert!(pick(LLAMA_REPO, "b9", Backend::Cuda, System::Linux, &linux[4..]).is_empty());
    assert!(pick(LLAMA_REPO, "b8", Backend::Cuda, System::Linux, &linux).is_empty());
    assert!(pick(LLAMA_REPO, "b9", Backend::Metal, System::Linux, &linux).is_empty());

    let strata = [
        "strata-inkling-0.1.70-linux-x86_64-cuda-cuda13.tar.gz",
        "strata-inkling-0.1.66-linux-x86_64-cuda-cuda13.tar.gz",
        "strata-inkling-0.1.66-windows-x86_64-cuda-cuda13.tar.gz",
        "strata-other-linux-x86_64-cuda-cuda13.tar.gz",
    ];
    assert_eq!(
        pick(STRATA_REPO, "v1", Backend::Cuda, System::Linux, &strata),
        vec![strata[1]]
    );
    assert_eq!(
        pick(STRATA_REPO, "v1", Backend::Cuda, System::Windows, &strata),
        vec![strata[2]]
    );
    assert!(pick(STRATA_REPO, "v1", Backend::Cuda, System::Linux, &strata[2..]).is_empty());
    assert!(pick(STRATA_REPO, "v1", Backend::Vulkan, System::Linux, &strata).is_empty());
}

#[test]
fn test_update_needs_a_published_digest() {
    let tmp = TempDir::new().unwrap();
    let name = "llama-b12700-bin-ubuntu-vulkan-x64.tar.gz";
    let bad_fields: [(&str, Value); 5] = [
        ("digest", Value::Null),
        ("digest", Value::String(format!("sha256:{}", "AB".repeat(32)))),
        ("digest", Value::String(format!("md5:{}", "ab".repeat(16)))),
        ("size", Value::String("1234".to_string())),
        ("size", Value::Bool(true)),
    ];
    for (field, val) in bad_fields {
        let host = FakeHost::linux_x64(tmp.path());
        let mut rel = make_release("b12700", &[name], false, false);
        rel["assets"][0][field] = val;
        host.http.push(FakeReply::json(Value::Array(vec![rel])));
        let err = newest_assets(&host, Backend::Vulkan, System::Linux, false).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!("GitHub did not publish a digest for {name}, so the update was not installed.")
        );
    }
}

#[test]
fn test_update_takes_the_first_compatible_release() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::linux_x64(tmp.path());
    let vk = |tag: &str| format!("llama-{tag}-bin-ubuntu-vulkan-x64.tar.gz");
    let releases = json!([
        make_release("b12703", &[&vk("b12703")], true, false),
        make_release("nightly", &[&vk("nightly")], false, true),
        make_release("b12702/../x", &[&vk("b12702/../x")], false, false),
        make_release("b12701", &["llama-b12701-bin-macos-arm64.tar.gz"], false, false),
        make_release("b12700", &[&vk("b12700")], false, true),
        make_release("b12699", &[&vk("b12699")], false, false),
    ]);
    host.http.push(FakeReply::json(releases));

    let (assets, tags) = newest_assets(&host, Backend::Vulkan, System::Linux, false).unwrap();
    assert_eq!(
        assets,
        vec![Asset::new(
            LLAMA_REPO,
            "b12700",
            vk("b12700"),
            "llama-b12700",
            "ab".repeat(32),
            1234
        )]
    );
    assert_eq!(tags, BTreeMap::from([(LLAMA_REPO.to_string(), "b12700".to_string())]));
    assert_eq!(
        host.http.calls()[0].url,
        "https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15"
    );
}

#[test]
fn test_update_lookup_failures_are_sentences() {
    let tmp = TempDir::new().unwrap();

    for status in [403u16, 429] {
        let host = FakeHost::linux_x64(tmp.path());
        host.http.push(FakeReply::status(status));
        let err = newest_assets(&host, Backend::Cpu, System::Linux, false).unwrap_err();
        assert!(err.to_string().contains("GitHub is limiting release lookups"));
    }

    let host = FakeHost::linux_x64(tmp.path());
    host.http.push(FakeReply::json(json!([make_release(
        "b12700",
        &["llama-b12700-ui.tar.gz"],
        false,
        false
    )])));
    let err = newest_assets(&host, Backend::Cpu, System::Linux, false).unwrap_err();
    assert_eq!(
        err.to_string(),
        "No compatible release was found for ggml-org/llama.cpp; keep the Tested engine."
    );

    let offline = "Could not look up ggml-org/llama.cpp releases on GitHub; check your connection and try Update again, or keep the Tested engine.";
    for reply in [
        FakeReply::transport_err("refused"),
        FakeReply::status(404),
        FakeReply::status(502),
        FakeReply::ok_bytes(b"<html>not json</html>"),
    ] {
        let h = FakeHost::linux_x64(tmp.path());
        h.http.push(reply);
        let err = newest_assets(&h, Backend::Cpu, System::Linux, false).unwrap_err();
        assert_eq!(err.to_string(), offline);
    }

    let odd_payloads = [
        json!({"message": "unexpected"}),
        json!([7, {"tag_name": ["b1"]}, {"tag_name": "b1", "assets": 7}, {"tag_name": "b2", "assets": ["x", {"name": ["y"]}, {"name": 3}]}]),
    ];
    for payload in odd_payloads {
        let h = FakeHost::linux_x64(tmp.path());
        h.http.push(FakeReply::json(payload));
        let err = newest_assets(&h, Backend::Cpu, System::Linux, false).unwrap_err();
        assert!(err.to_string().contains("No compatible release"));
    }
}

#[test]
fn test_update_installs_beside_the_tested_engine() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    fs::create_dir_all(&data).unwrap();

    let body = tarball(&[("llama-b12700/llama-server", b"newer")]);
    let name = "llama-b12700-bin-macos-arm64.tar.gz";
    let mut rel = make_release("b12700", &[name], false, false);
    rel["assets"][0]["digest"] = Value::String(format!("sha256:{}", sha256_hex(&body)));
    rel["assets"][0]["size"] = json!(body.len());
    rel["assets"][0]["browser_download_url"] = json!("https://example.invalid/elsewhere");

    fs::write(
        data.join("updates.json"),
        json!({
            "engines": { STRATA_REPO: "kept-folder" },
            "tags": { STRATA_REPO: "v0.2.20" },
            "source": "kept-source",
            "revision": "kept-revision"
        })
        .to_string(),
    )
    .unwrap();

    let host = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm"));
    host.http.push(FakeReply::json(json!([rel])));
    host.http.push(FakeReply::ok_bytes(&body));

    let catalog = AssetCatalog::pinned();
    let result = install(
        &host,
        &catalog,
        &data,
        &InstallOptions {
            update: true,
            ..Default::default()
        },
        |_| {},
    )
    .unwrap();

    let folder = data.join("updates").join("llama-b12700");
    assert_eq!(result.channel, "Updated");
    assert_eq!(result.installed, vec![name]);
    assert_eq!(
        fs::read(folder.join("llama-b12700").join("llama-server")).unwrap(),
        b"newer"
    );
    assert_eq!(
        host.http.calls()[1].url,
        format!("https://github.com/ggml-org/llama.cpp/releases/download/b12700/{name}")
    );
    assert!(!data.join("runtime").exists());

    let saved: Value =
        serde_json::from_str(&fs::read_to_string(data.join("updates.json")).unwrap()).unwrap();
    assert_eq!(
        saved,
        json!({
            "engines": {
                STRATA_REPO: "kept-folder",
                LLAMA_REPO: folder.to_string_lossy(),
            },
            "tags": {
                STRATA_REPO: "v0.2.20",
                LLAMA_REPO: "b12700",
            },
            "source": "kept-source",
            "revision": "kept-revision",
            "backend": "metal",
        })
    );
}

#[test]
fn test_update_that_cannot_be_unpacked_is_not_recorded() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let bad = build_raw_tar_gz("../escape.txt", b"x", tar::EntryType::Regular, None);
    let name = "llama-b12700-bin-macos-arm64.tar.gz";

    let mut rel = make_release("b12700", &[name], false, false);
    rel["assets"][0]["digest"] = Value::String(format!("sha256:{}", sha256_hex(&bad)));
    rel["assets"][0]["size"] = json!(bad.len());

    let host = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm"));
    host.http.push(FakeReply::json(json!([rel.clone()])));
    host.http.push(FakeReply::ok_bytes(&bad));

    let catalog = AssetCatalog::pinned();
    let opts = InstallOptions {
        update: true,
        ..Default::default()
    };
    let err = install(&host, &catalog, &data, &opts, |_| {}).unwrap_err();
    assert!(err.to_string().contains("unpacked safely"));
    assert!(!data.join("updates").join("escape.txt").exists());
    assert!(!data.join("updates.json").exists());
    assert!(scratch_dirs(&data).is_empty());

    let good = tarball(&[("llama-b12700/llama-server", b"newer")]);
    rel["assets"][0]["digest"] = Value::String(format!("sha256:{}", sha256_hex(&good)));
    rel["assets"][0]["size"] = json!(good.len());
    host.http.push(FakeReply::json(json!([rel])));
    host.http.push(FakeReply::ok_bytes(&good));
    install(&host, &catalog, &data, &opts, |_| {}).unwrap();
    assert_eq!(
        fs::read(
            data.join("updates")
                .join("llama-b12700")
                .join("llama-b12700")
                .join("llama-server")
        )
        .unwrap(),
        b"newer"
    );
}

#[test]
fn test_update_with_strata_records_its_source() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let llama = tarball(&[("llama-b12700/llama-server", b"engine")]);
    let libs = tarball(&[("cudart/libcublas.so.13", b"library")]);
    let strata = tarball(&[("strata-inkling", b"server")]);

    let names = [
        "llama-b12700-bin-ubuntu-cuda-13.5-x64.tar.gz",
        "cudart-llama-b12700-bin-ubuntu-cuda-13.5-x64.tar.gz",
        "strata-inkling-0.1.66-linux-x86_64-cuda-cuda13.tar.gz",
    ];
    let mut r0 = make_release("b12700", &names[..2], false, false);
    r0["assets"][0]["digest"] = Value::String(format!("sha256:{}", sha256_hex(&llama)));
    r0["assets"][0]["size"] = json!(llama.len());
    r0["assets"][1]["digest"] = Value::String(format!("sha256:{}", sha256_hex(&libs)));
    r0["assets"][1]["size"] = json!(libs.len());

    let mut r1 = make_release("v0.2.20", &names[2..], false, false);
    r1["assets"][0]["digest"] = Value::String(format!("sha256:{}", sha256_hex(&strata)));
    r1["assets"][0]["size"] = json!(strata.len());

    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_nvidia("RTX 5090", "12.0\n", "CUDA Version: 13.0");
    host.add_linux_vendor("card0", "0x10de");
    host.set_git(true);
    let cloned = host.install_fake_git(&"c".repeat(40), "");

    host.http.push(FakeReply::json(json!([r0])));
    host.http.push(FakeReply::json(json!([r1])));
    host.http.push(FakeReply::ok_bytes(&llama));
    host.http.push(FakeReply::ok_bytes(&libs));
    host.http.push(FakeReply::ok_bytes(&strata));

    let catalog = AssetCatalog::pinned();
    let result = install(
        &host,
        &catalog,
        &data,
        &InstallOptions {
            update: true,
            ..Default::default()
        },
        |_| {},
    )
    .unwrap();

    assert_eq!(result.installed, names);
    assert_eq!(cloned.lock().unwrap()[0], "v0.2.20");
    let updates = data.join("updates");
    let saved: Value =
        serde_json::from_str(&fs::read_to_string(data.join("updates.json")).unwrap()).unwrap();
    assert_eq!(
        saved,
        json!({
            "engines": {
                LLAMA_REPO: updates.join("llama-b12700").to_string_lossy(),
                STRATA_REPO: updates.join("strata-v0.2.20").to_string_lossy(),
            },
            "tags": {
                LLAMA_REPO: "b12700",
                STRATA_REPO: "v0.2.20",
            },
            "backend": "cuda",
            "source": updates.join("src-v0.2.20").to_string_lossy(),
            "revision": "c".repeat(40),
        })
    );
    assert!(updates.join("src-v0.2.20").join(".git").is_dir());
    assert!(updates.join("strata-v0.2.20").join("strata-inkling").is_file());
}

// ===========================================================================
// UnslothTest (8 library tests)
// ===========================================================================

#[test]
fn test_every_platform_has_a_pinned_unsloth_build() {
    let keys: BTreeSet<(System, Backend)> = PINNED_UNSLOTH.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        keys,
        BTreeSet::from([
            (System::Macos, Backend::Metal),
            (System::Linux, Backend::Vulkan),
            (System::Linux, Backend::Cpu),
            (System::Windows, Backend::Vulkan),
            (System::Windows, Backend::Cpu),
        ])
    );

    let mut all_names = BTreeSet::new();
    let mut total = 0usize;
    for &(_, rows) in PINNED_UNSLOTH {
        for a in rows {
            total += 1;
            all_names.insert(a.name);
            assert_eq!(
                (a.repo, a.tag, a.target),
                ("unslothai/llama.cpp", "b12649-mix-c7059d6", "llama-unsloth-b12649")
            );
            assert!(a.name.contains("b12649-mix-c7059d6"));
            assert_eq!(a.sha256.len(), 64);
            assert!(a.size > 10_000_000);
        }
    }
    for sys in [System::Linux, System::Windows] {
        let builds = unsloth_cuda_builds(sys);
        assert_eq!(builds.len(), 7);
        for b in builds {
            total += 1;
            all_names.insert(b.asset.name);
            assert!(b.asset.name.contains(&format!("-x64-{}-{}.", b.line, b.coverage)));
            assert_eq!(b.min_sm, *b.sms.iter().min().unwrap());
            assert_eq!(b.max_sm, *b.sms.iter().max().unwrap());
            let ext = if sys == System::Windows { ".zip" } else { ".tar.gz" };
            assert!(b.asset.name.ends_with(ext));
            assert_eq!(
                (b.asset.repo, b.asset.tag, b.asset.target),
                ("unslothai/llama.cpp", "b12649-mix-c7059d6", "llama-unsloth-b12649")
            );
        }
    }
    assert_eq!(all_names.len(), total);
    assert_eq!(program_for_repo(UNSLOTH_REPO), Some("llama-server"));
    assert_eq!(LLAMA_TAG, "b12633");
}

#[test]
fn test_cuda_build_follows_the_gpu_and_driver() {
    let chosen = |sys, caps: &[u16], ver| {
        unsloth_cuda(sys, caps, ver).map(|b| (b.line, b.coverage))
    };
    for sys in [System::Linux, System::Windows] {
        assert_eq!(chosen(sys, &[89], Some((13, 0))), Some(("cuda13", "older")));
        assert_eq!(chosen(sys, &[120], Some((13, 2))), Some(("cuda13", "newer")));
        assert_eq!(chosen(sys, &[89, 120], Some((13, 0))), Some(("cuda13", "newer")));
        assert_eq!(chosen(sys, &[75, 120], Some((13, 0))), Some(("cuda13", "portable")));
        assert_eq!(chosen(sys, &[120], Some((12, 8))), Some(("cuda12", "newer")));
        assert_eq!(chosen(sys, &[86], Some((12, 4))), Some(("cuda12", "older")));
        assert_eq!(chosen(sys, &[70], Some((13, 0))), Some(("cuda12", "older")));
        assert_eq!(chosen(sys, &[61], Some((13, 0))), Some(("cuda12", "legacy")));
        assert_eq!(chosen(sys, &[], Some((13, 0))), Some(("cuda13", "portable")));
        assert_eq!(chosen(sys, &[], Some((12, 6))), Some(("cuda12", "portable")));
        assert_eq!(chosen(sys, &[89], Some((12, 2))), None);
        assert_eq!(chosen(sys, &[89], None), None);
        assert_eq!(chosen(sys, &[130], Some((13, 0))), None);
    }
    assert_eq!(unsloth_cuda(System::Macos, &[89], Some((13, 0))), None);
}

#[test]
fn test_nvidia_capabilities_and_driver_are_read_from_nvidia_smi() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_nvidia(
        "RTX 5090",
        "8.9\n12.0\n8.9\n",
        "| NVIDIA-SMI 580.95  Driver Version: 580.95  CUDA Version: 13.0 |\n",
    );
    assert_eq!(nvidia_cuda(&host), (vec![89, 120], Some((13, 0))));

    let empty_host = FakeHost::linux_x64(tmp.path());
    assert_eq!(nvidia_cuda(&empty_host), (vec![], None));
}

#[test]
fn test_build_matches_the_mainline_choice() {
    let tmp = TempDir::new().unwrap();
    let catalog = AssetCatalog::pinned();

    let host = FakeHost::linux_x64(tmp.path());
    for &((sys, backend), rows) in PINNED_UNSLOTH {
        let (assets, used, note) = unsloth_build(&host, &catalog, backend, sys);
        assert_eq!(
            assets,
            rows.iter().map(|a| a.to_asset()).collect::<Vec<_>>()
        );
        assert_eq!(used, backend);
        assert!(note.is_empty());
    }

    let mut nv_host = FakeHost::linux_x64(tmp.path());
    nv_host.set_nvidia("RTX 4090", "8.9\n", "CUDA Version: 13.0");
    let (assets, used, note) = unsloth_build(&nv_host, &catalog, Backend::Cuda, System::Linux);
    assert_eq!(assets[0].name, "app-b12649-mix-c7059d6-linux-x64-cuda13-older.tar.gz");
    assert_eq!(used, Backend::Cuda);
    assert!(note.contains("cuda13 older"));

    let mut old_win = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm2"));
    old_win.set_nvidia("GTX 1080", "6.1\n", "CUDA Version: 12.2");
    old_win.files.insert(PathBuf::from(r"C:\Windows\System32\vulkan-1.dll"));
    let (assets, used, note) = unsloth_build(&old_win, &catalog, Backend::Cuda, System::Windows);
    assert_eq!(assets[0].name, "app-b12649-mix-c7059d6-windows-x64-vulkan.zip");
    assert_eq!(used, Backend::Vulkan);
    assert!(note.contains("No Unsloth CUDA build matches"));

    // No Vulkan loader -> CPU fallback
    struct NoVulkanLinux {
        http: FakeHttp,
    }
    impl EngineHost for NoVulkanLinux {
        fn system(&self) -> System { System::Linux }
        fn arch(&self) -> String { "x86_64".to_string() }
        fn which(&self, _: &str) -> Option<PathBuf> { None }
        fn file_exists(&self, _: &Path) -> bool { false }
        fn path_exists(&self, _: &Path) -> bool { false }
        fn env_var(&self, _: &str) -> Option<String> { None }
        fn run_command(&self, _: &Path, _: &[&str], _: &[(&str, &str)], _: Duration) -> io::Result<CommandOutput> {
            Err(io::Error::new(io::ErrorKind::NotFound, ""))
        }
        fn run_command_cancellable(&self, _: &Path, _: &[&str], _: &[(&str, &str)], _: Option<&CancelToken>) -> Result<i32, EngineError> {
            unreachable!()
        }
        fn linux_find_vulkan_library(&self) -> bool { false }
        fn windows_display_adapters(&self) -> Vec<(String, String)> { Vec::new() }
        fn free_space(&self, _: &Path) -> io::Result<u64> { Ok(0) }
        fn http_client(&self) -> &dyn HttpClient { &self.http }
    }
    let no_vk = NoVulkanLinux { http: FakeHttp::default() };
    let (assets, used, _) = unsloth_build(&no_vk, &catalog, Backend::Cuda, System::Linux);
    assert_eq!(assets[0].name, "app-b12649-mix-c7059d6-linux-x64-cpu.tar.gz");
    assert_eq!(used, Backend::Cpu);
}

#[test]
fn test_amd_gpu_gets_the_vulkan_build() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::linux_x64(tmp.path());
    host.add_linux_vendor("card0", "0x1002");
    host.linux_vulkan_lib = true;
    host.runtime_ready.insert(UNSLOTH_TARGET.to_string(), false);

    let p = unsloth_plan(&host, &AssetCatalog::pinned(), tmp.path(), None).unwrap();
    assert_eq!(p.backend, "vulkan");
    assert_eq!(p.assets[0].name, "app-b12649-mix-c7059d6-linux-x64-vulkan.tar.gz");
    assert_eq!(p.download_bytes, 32_911_246);
    assert!(!p.ready);
    assert!(p.installed.is_empty());
}

#[test]
fn test_unsupported_computer_has_no_unsloth_plan() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::new(System::Macos, "x86_64", tmp.path().join("drm"));
    host.cmd_handler = Some(Box::new(|_, _, _, _| {
        Ok(CommandOutput {
            status: 0,
            stdout: "0\n".to_string(),
            stderr: String::new(),
        })
    }));
    let p = unsloth_plan(&host, &AssetCatalog::pinned(), tmp.path(), None).unwrap();
    assert!(p.assets.is_empty());
    assert!(!p.ready);
    assert!(p.reason.contains("Apple Silicon"));
}

#[test]
fn test_install_places_the_unsloth_build_beside_the_tested_one() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let body = tarball(&[("build/llama-server", b"#!/bin/sh\n")]);
    let asset = asset_for(UNSLOTH_MAC, &body, UNSLOTH_REPO, UNSLOTH_TAG, UNSLOTH_TARGET);

    let host = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm"));
    host.http.push(FakeReply::ok(halves(&body)));

    let mut catalog = AssetCatalog::pinned();
    catalog
        .unsloth
        .insert((System::Macos, Backend::Metal), vec![asset.clone()]);

    let tested = data.join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(&tested).unwrap();
    fs::write(tested.join("llama-server"), "mainline").unwrap();

    let mut events = Vec::new();
    let opts = InstallOptions {
        release: Some("unsloth".to_string()),
        ..Default::default()
    };
    let result = install(&host, &catalog, &data, &opts, |e| events.push(e)).unwrap();

    assert_eq!(
        host.http.calls()[0].url,
        format!("https://github.com/unslothai/llama.cpp/releases/download/b12649-mix-c7059d6/{UNSLOTH_MAC}")
    );
    let folder = data.join("runtime").join(UNSLOTH_TARGET);
    assert!(folder.join("build").join("llama-server").is_file());
    assert_eq!(
        fs::read_to_string(folder.join(format!("{UNSLOTH_MAC}.installed"))).unwrap(),
        format!("sha256:{}", asset.sha256)
    );
    assert_eq!(fs::read_to_string(tested.join("llama-server")).unwrap(), "mainline");
    assert_eq!(result.channel, "Unsloth");
    assert_eq!(result.backend, "metal");
    assert_eq!(result.installed, vec![UNSLOTH_MAC]);
    assert!(!result.strata);
    assert_eq!(
        events.last().unwrap().message,
        "Unsloth's llama.cpp Metal build is ready."
    );
    assert_eq!(unsloth_installed(&host, &catalog, &data), UNSLOTH_MAC);

    let again = install(&host, &catalog, &data, &opts, |_| {}).unwrap();
    assert!(again.installed.is_empty());
    assert_eq!(again.skipped, vec![UNSLOTH_MAC]);
}

#[test]
fn test_install_refuses_unknown_releases_and_unsloth_updates() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm"));
    let catalog = AssetCatalog::pinned();

    let err = install(
        &host,
        &catalog,
        tmp.path(),
        &InstallOptions {
            release: Some("nightly".to_string()),
            ..Default::default()
        },
        |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("mainline or unsloth"));

    let err = install(
        &host,
        &catalog,
        tmp.path(),
        &InstallOptions {
            update: true,
            release: Some("unsloth".to_string()),
            ..Default::default()
        },
        |_| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("without Update"));
    assert!(host.http.calls().is_empty());
}

// ===========================================================================
// PlanTest (5 tests)
// ===========================================================================

#[test]
fn test_plan_lists_downloads_and_installed_state() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let mut host = FakeHost::linux_x64(tmp.path());
    host.add_linux_vendor("card0", "0x1002");
    host.linux_vulkan_lib = true;
    host.runtime_ready.insert(LLAMA_TARGET.to_string(), false);

    let catalog = AssetCatalog::pinned();
    let name = "llama-b12633-bin-ubuntu-vulkan-x64.tar.gz";

    let before = plan(&host, &catalog, &data, None).unwrap();
    assert_eq!(before.system, System::Linux);
    assert_eq!(before.arch, "x86_64");
    assert!(before.supported);
    assert_eq!(before.backend, "vulkan");
    assert_eq!(before.vendor, "amd");
    assert_eq!(before.reason, "AMD GPU detected, so the Vulkan build is used.");
    assert_eq!(before.tag, "b12633");
    assert_eq!(before.download_bytes, 36_909_894);
    assert_eq!(before.installed_backend, "");
    assert!(!before.engine_ready);
    assert!(!before.strata);

    let folder = data.join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(&folder).unwrap();
    let sha = pinned_llama(System::Linux, Backend::Vulkan)[0].sha256;
    fs::write(folder.join(format!("{name}.installed")), format!("sha256:{sha}\n")).unwrap();
    host.runtime_ready.insert(LLAMA_TARGET.to_string(), true);

    let after = plan(&host, &catalog, &data, None).unwrap();
    assert_eq!(after.download_bytes, 0);
    assert_eq!(after.installed_backend, "vulkan");
    assert!(after.assets[0].installed);
    assert!(after.engine_ready);

    let chosen = plan(&host, &catalog, &data, Some("cpu")).unwrap();
    assert_eq!(chosen.backend, "cpu");
    assert_eq!(chosen.reason, "The CPU build is used because you chose it.");
    assert_eq!(chosen.download_bytes, 23_225_608);
    assert_eq!(chosen.installed_backend, "vulkan");
    assert!(host.http.calls().is_empty());
}

#[test]
fn test_plan_includes_strata_only_with_cuda_and_git() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::new(System::Windows, "AMD64", tmp.path().join("drm"));
    host.set_nvidia("RTX 5090", "", "");
    host.set_git(true);

    let catalog = AssetCatalog::pinned();
    let ready = plan(&host, &catalog, tmp.path(), None).unwrap();
    assert!(ready.strata);
    assert_eq!(ready.assets.len(), 3);
    assert_eq!(ready.download_bytes, 225_649_717 + 426_314_199 + 411_426_893);

    host.set_git(false);
    let bare = plan(&host, &catalog, tmp.path(), None).unwrap();
    assert!(!bare.strata);
    assert_eq!(bare.assets.len(), 2);
    assert!(bare.notes[0].contains("Git is not installed"));
}

#[test]
fn test_markers_from_an_earlier_version_are_recognised() {
    let tmp = TempDir::new().unwrap();
    let data = tmp.path().join("data");
    let mut host = FakeHost::linux_x64(tmp.path());
    host.set_nvidia("RTX 5090", "", "");
    host.set_git(false);
    let catalog = AssetCatalog::pinned();

    let folder = data.join("runtime").join(LLAMA_TARGET);
    fs::create_dir_all(&folder).unwrap();
    assert_eq!(installed_backend(&host, &catalog, &data), "");

    let cuda_assets = pinned_llama(System::Linux, Backend::Cuda);
    for a in cuda_assets {
        fs::write(folder.join(format!("{}.installed", a.name)), format!("sha256:{}", a.sha256))
            .unwrap();
    }
    assert_eq!(installed_backend(&host, &catalog, &data), "cuda");

    fs::create_dir_all(folder.join("llama-b12633")).unwrap();
    fs::write(folder.join("llama-b12633").join("llama-server"), "engine from 0.3").unwrap();

    let result = install(&host, &catalog, &data, &InstallOptions::default(), |_| {}).unwrap();
    assert!(result.installed.is_empty());
    assert_eq!(
        result.skipped,
        cuda_assets.iter().map(|a| a.name.to_string()).collect::<Vec<_>>()
    );

    let last = cuda_assets.last().unwrap();
    fs::write(
        folder.join(format!("{}.installed", last.name)),
        format!("sha256:{}", "0".repeat(64)),
    )
    .unwrap();
    assert_eq!(installed_backend(&host, &catalog, &data), "");
}

#[test]
fn info_shares_a_hardware_snapshot_across_plans_and_rechecks_on_rescan() {
    let tmp = TempDir::new().unwrap();
    let mut host = FakeHost::new(System::Windows, "x86_64", tmp.path().join("drm"));
    let calls = Arc::new(Mutex::new(0));
    let probes = Arc::clone(&calls);
    host.which_map.insert("nvidia-smi".into(), PathBuf::from("nvidia-smi.exe"));
    host.cmd_handler = Some(Box::new(move |_, args, _, _| {
        let stdout = if args.first().copied() == Some("--query-gpu=name") {
            let mut n = probes.lock().unwrap();
            *n += 1;
            format!("GPU {n}")
        } else {
            String::new()
        };
        Ok(CommandOutput { status: 0, stdout, stderr: String::new() })
    }));
    let catalog = AssetCatalog::pinned();
    for pass in 1..=2 {
        let snapshot = info(&host, &catalog, tmp.path(), None).unwrap();
        assert_eq!(snapshot.plan.gpu, format!("GPU {pass}"));
        assert_eq!(snapshot.plan.backend, "cuda");
        assert_eq!(*calls.lock().unwrap(), pass);
    }
}

#[test]
fn test_info_adds_the_engine_list() {
    let tmp = TempDir::new().unwrap();
    let host = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm"));
    let catalog = AssetCatalog::pinned();

    let got = info(&host, &catalog, tmp.path(), Some("auto")).unwrap();
    let p = plan(&host, &catalog, tmp.path(), Some("auto")).unwrap();
    let u = unsloth_plan(&host, &catalog, tmp.path(), Some("auto")).unwrap();

    assert_eq!(got.plan, p);
    assert_eq!(got.unsloth, u);
    assert_eq!(got.plan.backend, "metal");
    assert_eq!(got.plan.download_bytes, 16_600_069);
    assert_eq!(got.unsloth.assets[0].name, UNSLOTH_MAC);
    assert_eq!(got.unsloth.assets[0].size, 13_205_152);
    assert_eq!((got.unsloth.backend.as_str(), got.unsloth.ready), ("metal", false));
}

#[test]
fn test_info_lists_engines_from_the_real_runtime() {
    let tmp = TempDir::new().unwrap();
    let catalog = AssetCatalog::pinned();

    let mac_host = FakeHost::new(System::Macos, "arm64", tmp.path().join("drm_mac"));
    let mac = info(&mac_host, &catalog, tmp.path(), None).unwrap();
    assert_eq!(mac.engines, vec!["Auto", "llama.cpp", "Custom"]);
    let support_keys: BTreeSet<&str> = mac.support.keys().map(String::as_str).collect();
    assert_eq!(support_keys, BTreeSet::from(ENGINES));
    assert!(mac.support["vLLM"].contains("on this Mac choose llama.cpp"));
    assert!(!mac.plan.engine_ready);

    let mut nv_host = FakeHost::linux_x64(tmp.path());
    nv_host.set_nvidia("RTX 5090", "", "");
    let box_info = info(&nv_host, &catalog, tmp.path(), Some("cuda")).unwrap();
    assert_eq!(
        box_info.engines,
        vec!["Auto", "Strata", "llama.cpp", "vLLM", "Custom"]
    );
    assert_eq!(box_info.support["Strata"], "");
    assert_eq!(
        available_engines(&nv_host, &catalog, tmp.path()),
        box_info.engines
    );
    assert_eq!(
        engine_support(&nv_host, &catalog, tmp.path()),
        box_info.support
    );

    // JSON round-trip
    let serialized = serde_json::to_string(&box_info).unwrap();
    let roundtrip: Value = serde_json::from_str(&serialized).unwrap();
    assert_eq!(roundtrip["backend"], "cuda");
}

// ===========================================================================
// Archive safety tests (zip & tar absolute paths, .., escaping symlinks/hardlinks)
// ===========================================================================

/// Construct a `.tar.gz` archive containing a raw path (bypassing `tar::Builder` safety checks)
/// so we can test that `unpack()` rejects malicious archives.
fn build_raw_tar_gz(
    raw_name: &str,
    body: &[u8],
    entry_type: tar::EntryType,
    link_target: Option<&str>,
) -> Vec<u8> {
    let mut header = [0u8; 512];
    let name_bytes = raw_name.as_bytes();
    header[..name_bytes.len().min(100)].copy_from_slice(&name_bytes[..name_bytes.len().min(100)]);
    header[100..108].copy_from_slice(b"0000755\0");
    header[108..116].copy_from_slice(b"0000000\0");
    header[116..124].copy_from_slice(b"0000000\0");
    let size_octal = format!("{:011o}\0", body.len());
    header[124..136].copy_from_slice(size_octal.as_bytes());
    header[136..148].copy_from_slice(b"00000000000\0");
    header[148..156].copy_from_slice(b"        ");
    header[156] = entry_type.as_byte();
    if let Some(target) = link_target {
        let tb = target.as_bytes();
        header[157..157 + tb.len().min(100)].copy_from_slice(&tb[..tb.len().min(100)]);
    }
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");

    let cksum: u32 = header.iter().map(|&b| b as u32).sum();
    let cksum_str = format!("{cksum:06o}\0 ");
    header[148..156].copy_from_slice(cksum_str.as_bytes());

    let mut raw_tar = Vec::new();
    raw_tar.extend_from_slice(&header);
    raw_tar.extend_from_slice(body);
    let rem = body.len() % 512;
    if rem != 0 {
        raw_tar.resize(raw_tar.len() + (512 - rem), 0);
    }
    raw_tar.resize(raw_tar.len() + 1024, 0);

    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&raw_tar).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn test_unpack_rejects_tar_traversal_absolute_and_escaping_links() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("target");

    let malicious = [
        ("abs.tar.gz", build_raw_tar_gz("/etc/evil", b"x", tar::EntryType::Regular, None)),
        ("dotdot.tar.gz", build_raw_tar_gz("sub/../../evil.txt", b"x", tar::EntryType::Regular, None)),
        ("sym-abs.tar.gz", build_raw_tar_gz("link", b"", tar::EntryType::Symlink, Some("/etc/passwd"))),
        ("sym-esc.tar.gz", build_raw_tar_gz("sub/link", b"", tar::EntryType::Symlink, Some("../../outside"))),
        ("hard-esc.tar.gz", build_raw_tar_gz("hl", b"", tar::EntryType::Link, Some("../outside"))),
        ("fifo.tar.gz", build_raw_tar_gz("pipe", b"", tar::EntryType::Fifo, None)),
    ];

    for (name, bytes) in malicious {
        let archive = tmp.path().join(name);
        fs::write(&archive, &bytes).unwrap();
        let err = unpack(&archive, &dest).unwrap_err();
        assert!(
            matches!(err, EngineError::Archive(_)),
            "{name} should fail with Archive error, got {err:?}"
        );
    }
    assert!(!tmp.path().join("evil.txt").exists());
}

#[test]
fn test_unpack_rejects_zip_traversal_absolute_and_escaping_symlink() {
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("target");

    // Zip with `../escape.txt`
    let dotdot_zip = zipped(&[("../escape.txt", b"evil")]);
    let p1 = tmp.path().join("dotdot.zip");
    fs::write(&p1, &dotdot_zip).unwrap();
    assert!(matches!(unpack(&p1, &dest), Err(EngineError::Archive(_))));

    // Zip with `/abs.txt`
    let abs_zip = zipped(&[("/abs.txt", b"evil")]);
    let p2 = tmp.path().join("abs.zip");
    fs::write(&p2, &abs_zip).unwrap();
    assert!(matches!(unpack(&p2, &dest), Err(EngineError::Archive(_))));

    // Zip with symlink pointing outside
    let mut cursor = io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        writer.add_symlink("sub/link", "../../outside", opts).unwrap();
        writer.finish().unwrap();
    }
    let p3 = tmp.path().join("sym.zip");
    fs::write(&p3, cursor.into_inner()).unwrap();
    assert!(matches!(unpack(&p3, &dest), Err(EngineError::Archive(_))));
    assert!(!tmp.path().join("escape.txt").exists());
}

// ===========================================================================
// Loopback HTTP integration test using UreqHttpClient
// ===========================================================================

#[test]
fn test_loopback_http_download_via_ureq_client() {
    let body = tarball(&[("llama-loop/llama-server", b"loopback-binary")]);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let body_clone = body.clone();

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut req_buf = [0u8; 1024];
        let _ = stream.read(&mut req_buf);
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_clone.len()
        );
        stream.write_all(header.as_bytes()).unwrap();
        stream.write_all(&body_clone).unwrap();
    });

    let tmp = TempDir::new().unwrap();
    let client = UreqHttpClient::new();
    let dest = tmp.path().join("loop.tar.gz");
    let sha = sha256_hex(&body);
    let url = format!("http://{addr}/loop.tar.gz");

    let opts = eva_catalog::FetchOptions {
        size: Some(body.len() as u64),
        sha256: Some(&sha),
        ..Default::default()
    };
    let path = eva_catalog::fetch(&url, &dest, &opts, &client, |_, _| {}).unwrap();
    server.join().unwrap();

    let out = tmp.path().join("unpacked");
    unpack(&path, &out).unwrap();
    assert_eq!(
        fs::read(out.join("llama-loop").join("llama-server")).unwrap(),
        b"loopback-binary"
    );
}

//! Tests for `eva-packs` using fake hosts, fake HTTP/disk providers, and temporary folders.
//! No test touches the network or any real user install.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eva_catalog::{
    Backend as CatBackend, CancelToken, Catalog, CatalogEntry, CatalogFile, CatalogFs,
    CatalogMemoryModel, CatalogMeta, CatalogSettings, DiskSpace, DownloadRegistry, FileRole,
    HttpClient, HttpError, HttpStream, KvPrecision, RealFs, Status, ToolCalling,
};
use eva_engines::{
    Asset, AssetCatalog, Backend as EngineBackend, CommandOutput, EngineError, EngineHost,
    System, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET,
};
use eva_hardware::{
    Backend as HwBackend, GpuInfo, GpuSource, GpuVendor, HardwareInfo, MemoryKind, OsKind,
    SCHEMA_VERSION,
};
use eva_packs::{
    apply_pack, builtin_packs, get_pack, list_packs, load_registry, plan_pack, remove_pack,
    ExistingLocalModel, LocalModelOutcome, ModelKind, PackError, PackHost, PackOptions, PackRef,
    PackStatus, StepKind, StepOutcome, TotalBytes, JARGON_DENY_LIST,
};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// Minimal pure-Rust stored ZIP builder + SHA-256 helper for fake engine assets
// ---------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Build a minimal valid stored (uncompressed) ZIP archive containing the given `(name, data)` entries.
fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = data.len() as u32;

        // Local file header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // compression = stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // compression = stored
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    let count = entries.len() as u16;
    out.extend_from_slice(&central);

    // End of central directory record
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

/// Pure-Rust SHA-256 (FIPS 180-4) used only in tests to populate fake asset checksums.
fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut hex = String::with_capacity(64);
    for word in h {
        hex.push_str(&format!("{word:08x}"));
    }
    hex
}

// ---------------------------------------------------------------------------
// Hardware fixtures
// ---------------------------------------------------------------------------

fn hw_small_laptop() -> HardwareInfo {
    HardwareInfo {
        schema: SCHEMA_VERSION,
        os: OsKind::Linux,
        arch: "x86_64".to_string(),
        cpu: "Generic Laptop CPU".to_string(),
        cpu_cores: 4,
        ram_gib: 8.0,
        ram_free_gib: 5.5,
        unified: false,
        gpus: Vec::new(),
        primary: None,
        gpu_vendor: GpuVendor::None,
        backend: HwBackend::Cpu,
        memory_kind: MemoryKind::Ram,
        memory_gib: Some(8.0),
        free_gib: Some(5.5),
        working_set_gib: None,
        working_set_source: None,
        label: "8 GiB RAM, CPU only".to_string(),
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

fn hw_gpu_16gb() -> HardwareInfo {
    HardwareInfo {
        schema: SCHEMA_VERSION,
        os: OsKind::Linux,
        arch: "x86_64".to_string(),
        cpu: "Generic Desktop CPU".to_string(),
        cpu_cores: 12,
        ram_gib: 32.0,
        ram_free_gib: 24.0,
        unified: false,
        gpus: vec![GpuInfo::new(
            GpuVendor::Nvidia,
            "Sample 16 GB Card",
            Some(16.0),
            Some(15.2),
            GpuSource::NvidiaSmi,
            None,
            Some("560.0".to_string()),
        )],
        primary: Some(0),
        gpu_vendor: GpuVendor::Nvidia,
        backend: HwBackend::Cuda,
        memory_kind: MemoryKind::Vram,
        memory_gib: Some(16.0),
        free_gib: Some(15.2),
        working_set_gib: None,
        working_set_source: None,
        label: "Sample 16 GB Card".to_string(),
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

fn hw_no_gpu_32gb() -> HardwareInfo {
    HardwareInfo {
        schema: SCHEMA_VERSION,
        os: OsKind::Linux,
        arch: "x86_64".to_string(),
        cpu: "Generic Workstation CPU".to_string(),
        cpu_cores: 8,
        ram_gib: 32.0,
        ram_free_gib: 26.0,
        unified: false,
        gpus: Vec::new(),
        primary: None,
        gpu_vendor: GpuVendor::None,
        backend: HwBackend::Cpu,
        memory_kind: MemoryKind::Ram,
        memory_gib: Some(32.0),
        free_gib: Some(26.0),
        working_set_gib: None,
        working_set_source: None,
        label: "32 GiB RAM, CPU only".to_string(),
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

fn hw_tiny_no_gpu_4gb() -> HardwareInfo {
    HardwareInfo {
        schema: SCHEMA_VERSION,
        os: OsKind::Linux,
        arch: "x86_64".to_string(),
        cpu: "Tiny CPU".to_string(),
        cpu_cores: 2,
        ram_gib: 4.0,
        ram_free_gib: 2.5,
        unified: false,
        gpus: Vec::new(),
        primary: None,
        gpu_vendor: GpuVendor::None,
        backend: HwBackend::Cpu,
        memory_kind: MemoryKind::Ram,
        memory_gib: Some(4.0),
        free_gib: Some(2.5),
        working_set_gib: None,
        working_set_source: None,
        label: "4 GiB RAM, CPU only".to_string(),
        unknown: Vec::new(),
        notes: Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Fake PackHost, EngineHost, HttpClient, and DiskSpace
// ---------------------------------------------------------------------------

struct FakeDiskSpace {
    free: u64,
}

impl DiskSpace for FakeDiskSpace {
    fn free_bytes(&self, _folder: &Path) -> io::Result<u64> {
        Ok(self.free)
    }
}

struct FakeHttpClient {
    responses: HashMap<String, Vec<u8>>,
    calls: Mutex<Vec<String>>,
    total_calls: AtomicUsize,
}

impl FakeHttpClient {
    fn new() -> Self {
        Self {
            responses: HashMap::new(),
            calls: Mutex::new(Vec::new()),
            total_calls: AtomicUsize::new(0),
        }
    }

    fn insert(&mut self, url: impl Into<String>, body: Vec<u8>) {
        self.responses.insert(url.into(), body);
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn count_for(&self, needle: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.contains(needle))
            .count()
    }
}

impl HttpClient for FakeHttpClient {
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        _timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        self.total_calls.fetch_add(1, Ordering::SeqCst);
        self.calls.lock().unwrap().push(url.to_string());

        let Some(data) = self.responses.get(url) else {
            return Ok(HttpStream {
                status: 404,
                headers: BTreeMap::new(),
                body: Box::new(Cursor::new(Vec::new())),
            });
        };

        // Support Range resume header if present.
        let mut start = 0usize;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("range") {
                if let Some(rest) = v.strip_prefix("bytes=") {
                    if let Some(from) = rest.strip_suffix('-') {
                        if let Ok(n) = from.parse::<usize>() {
                            start = n.min(data.len());
                        }
                    }
                }
            }
        }

        let slice = data[start..].to_vec();
        let mut resp_headers = BTreeMap::new();
        resp_headers.insert("content-length".to_string(), slice.len().to_string());
        let status = if start > 0 { 206 } else { 200 };
        Ok(HttpStream {
            status,
            headers: resp_headers,
            body: Box::new(Cursor::new(slice)),
        })
    }
}

struct FakeEngineHost {
    nvidia: bool,
    free_bytes: u64,
    http: FakeHttpClient,
}

impl EngineHost for FakeEngineHost {
    fn system(&self) -> System {
        System::Linux
    }

    fn arch(&self) -> String {
        "x86_64".to_string()
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        if self.nvidia && program == "nvidia-smi" {
            Some(PathBuf::from("/usr/bin/nvidia-smi"))
        } else {
            None
        }
    }

    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn env_var(&self, _key: &str) -> Option<String> {
        None
    }

    fn run_command(
        &self,
        program: &Path,
        args: &[&str],
        _env: &[(&str, &str)],
        _timeout: Duration,
    ) -> io::Result<CommandOutput> {
        if self.nvidia && program.ends_with("nvidia-smi") {
            let stdout = if args.iter().any(|a| a.contains("query-gpu")) {
                "Sample 16 GB Card, 16384 MiB\n".to_string()
            } else {
                "CUDA Version: 12.6\n".to_string()
            };
            return Ok(CommandOutput {
                status: 0,
                stdout,
                stderr: String::new(),
            });
        }
        Ok(CommandOutput {
            status: 1,
            stdout: String::new(),
            stderr: "not found".to_string(),
        })
    }

    fn run_command_cancellable(
        &self,
        _program: &Path,
        _args: &[&str],
        _env: &[(&str, &str)],
        _cancel: Option<&CancelToken>,
    ) -> Result<i32, EngineError> {
        Ok(0)
    }

    fn linux_drm_root(&self) -> PathBuf {
        PathBuf::from("/nonexistent-drm-root-for-tests")
    }

    fn linux_find_vulkan_library(&self) -> bool {
        false
    }

    fn windows_display_adapters(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn free_space(&self, _path: &Path) -> io::Result<u64> {
        Ok(self.free_bytes)
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.http
    }
}

struct FakePackHost {
    engine: FakeEngineHost,
    disk: FakeDiskSpace,
    fs: RealFs,
    model_catalog: Option<Catalog>,
    engine_catalog: AssetCatalog,
    registry: DownloadRegistry,
}

impl FakePackHost {
    /// Host using the real built-in model catalog (for hardware-matrix planning tests).
    fn with_builtin_catalog(nvidia: bool, free_bytes: u64) -> Self {
        Self {
            engine: FakeEngineHost {
                nvidia,
                free_bytes,
                http: FakeHttpClient::new(),
            },
            disk: FakeDiskSpace { free: free_bytes },
            fs: RealFs,
            model_catalog: None,
            engine_catalog: AssetCatalog::pinned(),
            registry: DownloadRegistry::new(),
        }
    }

    /// Host with tiny fake engine archive + tiny fake model files (for apply/cancel/remove tests).
    fn with_fake_downloads(free_bytes: u64) -> Self {
        let zip_bytes = build_stored_zip(&[
            ("llama-server", b"#!/bin/sh\necho fake-server\n"),
            ("llama-server.exe", b"fake-server-exe"),
        ]);
        let zip_sha = sha256_hex(&zip_bytes);
        let asset = Asset::new(
            LLAMA_REPO,
            LLAMA_TAG,
            "fake-llama-cpu.zip",
            LLAMA_TARGET,
            zip_sha,
            zip_bytes.len() as u64,
        );
        let asset_url = asset.download_url();

        let mut engine_catalog = AssetCatalog {
            llama: BTreeMap::new(),
            unsloth: BTreeMap::new(),
            strata: BTreeMap::new(),
        };
        engine_catalog
            .llama
            .insert((System::Linux, EngineBackend::Cpu), vec![asset.clone()]);
        engine_catalog
            .llama
            .insert((System::Linux, EngineBackend::Cuda), vec![asset]);

        let model_bytes = b"fake-compact-model-contents-for-pack-tests-0123456789".to_vec();
        let model_sha = sha256_hex(&model_bytes);
        let model_url = format!(
            "{}/demo-org/demo-small/resolve/main/demo-small.bin",
            eva_catalog::DEFAULT_HUB
        );

        let code_model_bytes = b"fake-code-model-contents-for-pack-tests-abcdef".to_vec();
        let code_model_sha = sha256_hex(&code_model_bytes);
        let code_model_url = format!(
            "{}/demo-org/demo-code/resolve/main/demo-code.bin",
            eva_catalog::DEFAULT_HUB
        );

        let mut http = FakeHttpClient::new();
        http.insert(asset_url, zip_bytes);
        http.insert(model_url, model_bytes.clone());
        http.insert(code_model_url, code_model_bytes.clone());

        let small_entry = CatalogEntry {
            id: "demo-small-4b".to_string(),
            model: "demo-small-4b".to_string(),
            label: "Demo Small 4B".to_string(),
            repo: "demo-org/demo-small".to_string(),
            revision: "main".to_string(),
            engine: "llama.cpp".to_string(),
            licence: "Apache-2.0".to_string(),
            licence_note: String::new(),
            backends: vec![CatBackend::Cpu, CatBackend::Cuda, CatBackend::Vulkan],
            min_memory_gib: 0.0,
            rank: 1,
            status: Status::Measured,
            tool_calling: ToolCalling::Ok,
            why: "Compact test model.".to_string(),
            settings: CatalogSettings {
                engine: "llama.cpp".to_string(),
                kv: "q8_0".to_string(),
                draft: false,
                lora: false,
                vision: false,
                context: 16384,
                thinking: None,
                engine_args: None,
            },
            kv: KvPrecision::Q8_0,
            extras: Vec::new(),
            files: vec![CatalogFile {
                repo: "demo-org/demo-small".to_string(),
                revision: "main".to_string(),
                path: "demo-small.bin".to_string(),
                name: "demo-small.bin".to_string(),
                bytes: model_bytes.len() as u64,
                sha256: Some(model_sha),
                role: FileRole::Weights,
            }],
            download_bytes: model_bytes.len() as u64,
            resident_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
            lora_bytes: 0,
            memory_model: CatalogMemoryModel::Measured { need_gib: 3.0 },
            drafter: Vec::new(),
            evidence: None,
            measured_on: None,
        };

        let code_entry = CatalogEntry {
            id: "demo-code-16b".to_string(),
            model: "demo-code-16b".to_string(),
            label: "Demo Code 16B".to_string(),
            repo: "demo-org/demo-code".to_string(),
            revision: "main".to_string(),
            engine: "llama.cpp".to_string(),
            licence: "Apache-2.0".to_string(),
            licence_note: String::new(),
            backends: vec![CatBackend::Cpu, CatBackend::Cuda, CatBackend::Vulkan],
            min_memory_gib: 12.0,
            rank: 1,
            status: Status::Measured,
            tool_calling: ToolCalling::Good,
            why: "Code test model.".to_string(),
            settings: CatalogSettings {
                engine: "llama.cpp".to_string(),
                kv: "q8_0".to_string(),
                draft: false,
                lora: false,
                vision: false,
                context: 32768,
                thinking: None,
                engine_args: None,
            },
            kv: KvPrecision::Q8_0,
            extras: Vec::new(),
            files: vec![CatalogFile {
                repo: "demo-org/demo-code".to_string(),
                revision: "main".to_string(),
                path: "demo-code.bin".to_string(),
                name: "demo-code.bin".to_string(),
                bytes: code_model_bytes.len() as u64,
                sha256: Some(code_model_sha),
                role: FileRole::Weights,
            }],
            download_bytes: code_model_bytes.len() as u64,
            resident_bytes: 9 * 1024 * 1024 * 1024, // 9 GiB
            lora_bytes: 0,
            memory_model: CatalogMemoryModel::Measured { need_gib: 11.0 },
            drafter: Vec::new(),
            evidence: None,
            measured_on: None,
        };

        let catalog = Catalog {
            meta: CatalogMeta {
                schema: 1,
                updated: "2026-01-01".to_string(),
                engine_build: LLAMA_TAG.to_string(),
            },
            entries: vec![small_entry, code_entry],
        };

        Self {
            engine: FakeEngineHost {
                nvidia: false,
                free_bytes,
                http,
            },
            disk: FakeDiskSpace { free: free_bytes },
            fs: RealFs,
            model_catalog: Some(catalog),
            engine_catalog,
            registry: DownloadRegistry::new(),
        }
    }
}

impl PackHost for FakePackHost {
    fn engine_host(&self) -> &dyn EngineHost {
        &self.engine
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.engine.http
    }

    fn disk_space(&self) -> &dyn DiskSpace {
        &self.disk
    }

    fn catalog_fs(&self) -> &dyn CatalogFs {
        &self.fs
    }

    fn model_catalog(&self) -> Result<Catalog, PackError> {
        if let Some(ref cat) = self.model_catalog {
            Ok(cat.clone())
        } else {
            eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll)
                .map_err(|err| PackError::Catalog(err.to_string()))
        }
    }

    fn engine_catalog(&self) -> AssetCatalog {
        self.engine_catalog.clone()
    }

    fn download_registry(&self) -> Option<&DownloadRegistry> {
        Some(&self.registry)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[test]
fn builtin_packs_have_plain_texts_and_no_jargon() {
    let packs = builtin_packs();
    assert_eq!(packs.len(), 5);

    let names: Vec<&str> = packs.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Just chat with models I already pay for",
            "Private chat on this computer",
            "Coding helper",
            "Research and reading",
            "Notes from recordings",
        ]
    );

    for pack in &packs {
        // Two plain sentences in summary.
        let sentences: Vec<&str> = pack
            .summary
            .split('.')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(
            sentences.len(),
            2,
            "pack '{}' summary should have exactly 2 plain sentences: {:?}",
            pack.id,
            pack.summary
        );

        let combined = format!("{} {} {}", pack.name, pack.summary, pack.needs.join(" "))
            .to_ascii_lowercase();
        for banned in JARGON_DENY_LIST {
            assert!(
                !combined.contains(&banned.to_ascii_lowercase()),
                "pack '{}' contains forbidden jargon word '{}': {}",
                pack.id,
                banned,
                combined
            );
        }

        // Every built-in pack lists short plain needs with no vendor names.
        assert!(
            !pack.needs.is_empty(),
            "pack '{}' must define plain-language needs",
            pack.id
        );
        let vendor_names = [
            "nvidia", "amd", "intel", "apple", "openai", "anthropic", "google", "github",
            "notion", "brave", "claude", "chatgpt", "gemini",
        ];
        for need in &pack.needs {
            assert!(!need.trim().is_empty());
            let lower = need.to_ascii_lowercase();
            for vendor in vendor_names {
                assert!(
                    !lower.contains(vendor),
                    "pack '{}' need '{}' must not name vendor '{}'",
                    pack.id,
                    need,
                    vendor
                );
            }
        }
    }
}

#[test]
fn plan_all_builtin_packs_across_hardware_profiles() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let plenty_disk = 200 * 1024 * 1024 * 1024u64;

    // 1. Small laptop (8 GiB RAM, no discrete GPU)
    let laptop_host = FakePackHost::with_builtin_catalog(false, plenty_disk);
    let laptop_hw = hw_small_laptop();
    for pack in builtin_packs() {
        let plan = plan_pack(&laptop_host, &pack, &laptop_hw, &opts).unwrap();
        assert!(
            plan.can_apply(),
            "small laptop plan for '{}' should be applicable, got refusal: {:?}",
            pack.id,
            plan.refusal
        );
        if pack.id == "paid-chat" {
            assert_eq!(plan.total_download_bytes, 0);
            assert_eq!(plan.total_disk_bytes, 0);
            assert_eq!(plan.local_model, LocalModelOutcome::NotNeeded);
        } else {
            assert!(
                matches!(plan.local_model, LocalModelOutcome::Selected { .. }),
                "small laptop should pick a compact model for '{}', got {:?}",
                pack.id,
                plan.local_model
            );
            assert!(plan.total_download_bytes > 0);
            assert!(plan.total_disk_bytes >= plan.total_download_bytes);
        }
        // Check no jargon in generated step sentences.
        for step in &plan.steps {
            let lower = step.description.to_ascii_lowercase();
            for banned in JARGON_DENY_LIST {
                assert!(
                    !lower.contains(&banned.to_ascii_lowercase()),
                    "step description contains jargon '{}': {}",
                    banned,
                    step.description
                );
            }
        }
    }

    // 2. 16 GB graphics card (NVIDIA 16 GiB, CUDA)
    let gpu_host = FakePackHost::with_builtin_catalog(true, plenty_disk);
    let gpu_hw = hw_gpu_16gb();
    let private_plan =
        plan_pack(&gpu_host, &get_pack("private-chat").unwrap(), &gpu_hw, &opts).unwrap();
    let coding_plan =
        plan_pack(&gpu_host, &get_pack("coding-helper").unwrap(), &gpu_hw, &opts).unwrap();
    let research_plan = plan_pack(
        &gpu_host,
        &get_pack("research-reading").unwrap(),
        &gpu_hw,
        &opts,
    )
    .unwrap();
    let notes_plan = plan_pack(
        &gpu_host,
        &get_pack("recording-notes").unwrap(),
        &gpu_hw,
        &opts,
    )
    .unwrap();
    let paid_plan =
        plan_pack(&gpu_host, &get_pack("paid-chat").unwrap(), &gpu_hw, &opts).unwrap();

    assert!(paid_plan.can_apply());
    assert_eq!(paid_plan.total_download_bytes, 0);
    assert!(private_plan.can_apply());
    assert!(coding_plan.can_apply());
    assert!(research_plan.can_apply());
    assert!(notes_plan.can_apply());

    // On a 16 GB GPU, coding-helper picks a tool-capable 16 GB tier model while private-chat picks a smaller quick model.
    let private_pick = match &private_plan.local_model {
        LocalModelOutcome::Selected { pick_id, .. } => pick_id.clone(),
        other => panic!("expected selected model for private-chat, got {other:?}"),
    };
    let coding_pick = match &coding_plan.local_model {
        LocalModelOutcome::Selected { pick_id, .. } => pick_id.clone(),
        other => panic!("expected selected model for coding-helper, got {other:?}"),
    };
    let notes_pick = match &notes_plan.local_model {
        LocalModelOutcome::Selected { pick_id, .. } => pick_id.clone(),
        other => panic!("expected selected model for recording-notes, got {other:?}"),
    };
    assert_ne!(
        private_pick, coding_pick,
        "16 GB GPU should differentiate small-and-quick ({private_pick}) from good-at-code ({coding_pick})"
    );
    assert_eq!(
        private_pick, notes_pick,
        "private-chat and recording-notes both request SmallAndQuick and should share the same pick"
    );

    // 3a. Computer with no graphics card (32 GiB RAM, CPU-only)
    let cpu32_host = FakePackHost::with_builtin_catalog(false, plenty_disk);
    let cpu32_hw = hw_no_gpu_32gb();
    for pack in builtin_packs() {
        let plan = plan_pack(&cpu32_host, &pack, &cpu32_hw, &opts).unwrap();
        assert!(plan.can_apply(), "32 GiB CPU-only should plan '{}'", pack.id);
    }

    // 3b. Computer with no graphics card and too little RAM (4 GiB) -> NoFit + offer without local model
    let tiny_hw = hw_tiny_no_gpu_4gb();
    let tiny_coding = plan_pack(
        &cpu32_host,
        &get_pack("coding-helper").unwrap(),
        &tiny_hw,
        &opts,
    )
    .unwrap();
    assert!(!tiny_coding.can_apply());
    assert!(matches!(
        tiny_coding.local_model,
        LocalModelOutcome::NoFit {
            can_run_without_local_model: true,
            offer: Some(_),
            ..
        }
    ));

    // Accepting the fallback offer without a local model produces an applicable plan with kits only.
    let without_local = opts.clone().without_local_model(true);
    let fallback_coding = plan_pack(
        &cpu32_host,
        &get_pack("coding-helper").unwrap(),
        &tiny_hw,
        &without_local,
    )
    .unwrap();
    assert!(fallback_coding.can_apply());
    assert_eq!(fallback_coding.local_model, LocalModelOutcome::SkippedByChoice);
    assert_eq!(fallback_coding.total_download_bytes, 0);
    assert!(fallback_coding
        .steps
        .iter()
        .all(|s| matches!(s.kind, StepKind::Kit { .. })));

    // Private chat is local-only, so it does NOT offer running without a local model.
    let tiny_private = plan_pack(
        &cpu32_host,
        &get_pack("private-chat").unwrap(),
        &tiny_hw,
        &opts,
    )
    .unwrap();
    assert!(!tiny_private.can_apply());
    assert!(matches!(
        tiny_private.local_model,
        LocalModelOutcome::NoFit {
            can_run_without_local_model: false,
            offer: None,
            ..
        }
    ));
}

#[test]
fn apply_stop_halfway_and_resume_without_repeating_finished_steps() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let host = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    let hw = hw_no_gpu_32gb();
    let pack = get_pack("private-chat").unwrap();

    // Before apply: all packs are NotSetUp.
    let states = list_packs(&host, &hw, &opts).unwrap();
    assert!(states
        .iter()
        .all(|s| matches!(s.status, PackStatus::NotSetUp)));

    // First apply: cancel as soon as the engine step completes (phase == "done" on engine).
    let plan1 = plan_pack(&host, &pack, &hw, &opts).unwrap();
    assert!(plan1.can_apply());
    assert_eq!(plan1.steps.len(), 3); // engine, model, kit:general

    let cancel = CancelToken::new();
    let cancel_in_cb = cancel.clone();
    let mut events1 = Vec::new();
    let report1 = apply_pack(&host, &plan1, Some(cancel), |ev| {
        if ev.step_id == "engine" && ev.phase == "done" {
            cancel_in_cb.cancel();
        }
        events1.push(ev);
    })
    .unwrap();

    assert!(!report1.completed);
    assert!(report1.cancelled);
    assert!(!events1.is_empty());
    assert_eq!(report1.steps[0].outcome, StepOutcome::Applied);
    assert_eq!(report1.steps[1].outcome, StepOutcome::Cancelled);
    assert_eq!(host.engine.http.count_for("fake-llama-cpu.zip"), 1);

    // Listing now shows private-chat as PartlySetUp with what is missing.
    let mid_states = list_packs(&host, &hw, &opts).unwrap();
    let mid_private = mid_states
        .iter()
        .find(|s| s.pack.id == "private-chat")
        .unwrap();
    match &mid_private.status {
        PackStatus::PartlySetUp { missing } => {
            assert_eq!(missing.len(), 2, "expected model and kit missing: {missing:?}");
        }
        other => panic!("expected PartlySetUp, got {other:?}"),
    }

    // Re-plan and apply again: engine step must already be done and NOT re-downloaded.
    let plan2 = plan_pack(&host, &pack, &hw, &opts).unwrap();
    assert!(plan2.steps[0].done, "engine step should be marked done on resume");
    assert!(!plan2.steps[1].done, "model step should still need downloading");
    assert!(!plan2.steps[2].done, "kit step should still need copying");

    let report2 = apply_pack(&host, &plan2, None, |_| {}).unwrap();
    assert!(report2.completed);
    assert!(!report2.cancelled);
    assert_eq!(report2.steps[0].outcome, StepOutcome::AlreadyDone);
    assert_eq!(report2.steps[1].outcome, StepOutcome::Applied);
    assert_eq!(report2.steps[2].outcome, StepOutcome::Applied);

    // Engine archive was downloaded only once across both runs.
    assert_eq!(host.engine.http.count_for("fake-llama-cpu.zip"), 1);
    assert_eq!(host.engine.http.count_for("demo-small.bin"), 1);

    // Final listing shows private-chat as Ready with 0 remaining download bytes.
    let final_states = list_packs(&host, &hw, &opts).unwrap();
    let final_private = final_states
        .iter()
        .find(|s| s.pack.id == "private-chat")
        .unwrap();
    assert_eq!(final_private.status, PackStatus::Ready);
    assert_eq!(final_private.download_bytes, 0);
}

#[test]
fn two_packs_sharing_a_model_keep_it_until_both_removed_and_never_touch_user_files() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let host = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    let hw = hw_no_gpu_32gb();

    // Create unrelated user files and sessions in data_dir.
    let user_note = tmp.path().join("my-notes.txt");
    let session_dir = tmp.path().join("sessions");
    fs::create_dir_all(&session_dir).unwrap();
    let session_file = session_dir.join("session-1.json");
    let config_file = tmp.path().join("eva.toml");
    fs::write(&user_note, "do not delete").unwrap();
    fs::write(&session_file, "{\"messages\":[]}").unwrap();
    fs::write(&config_file, "[eva]\n").unwrap();

    // Apply private-chat and recording-notes (both share engine, demo-small-4b model, and general kit).
    let private_pack = get_pack("private-chat").unwrap();
    let notes_pack = get_pack("recording-notes").unwrap();
    assert_eq!(private_pack.model_kind, Some(ModelKind::SmallAndQuick));
    assert_eq!(notes_pack.model_kind, Some(ModelKind::SmallAndQuick));

    let plan_private = plan_pack(&host, &private_pack, &hw, &opts).unwrap();
    let rep_private = apply_pack(&host, &plan_private, None, |_| {}).unwrap();
    assert!(rep_private.completed);

    let plan_notes = plan_pack(&host, &notes_pack, &hw, &opts).unwrap();
    // All steps are already on disk from private-chat!
    assert_eq!(plan_notes.total_download_bytes, 0);
    let rep_notes = apply_pack(&host, &plan_notes, None, |_| {}).unwrap();
    assert!(rep_notes.completed);

    let model_file = opts
        .models_dir
        .join("demo-org--demo-small")
        .join("demo-small.bin");
    assert!(model_file.is_file());

    // Remove private-chat: shared model must remain on disk because recording-notes still needs it.
    let rm1 = remove_pack(&opts.data_dir, "private-chat").unwrap();
    assert!(rm1.was_installed);
    assert!(
        rm1.kept_shared_files.iter().any(|p| p == &model_file),
        "shared model should be reported in kept_shared_files"
    );
    let shared_model_entry = rm1
        .kept_shared
        .iter()
        .find(|entry| entry.file == model_file)
        .expect("shared model should be reported in kept_shared with owners");
    assert_eq!(
        shared_model_entry.used_by,
        vec![PackRef {
            id: "recording-notes".to_string(),
            name: "Notes from recordings".to_string(),
        }]
    );
    assert!(
        model_file.is_file(),
        "shared model must stay on disk while recording-notes is still installed"
    );

    // recording-notes must still be Ready; private-chat must be NotSetUp.
    let states = list_packs(&host, &hw, &opts).unwrap();
    assert_eq!(
        states.iter().find(|s| s.pack.id == "recording-notes").unwrap().status,
        PackStatus::Ready
    );
    assert_eq!(
        states.iter().find(|s| s.pack.id == "private-chat").unwrap().status,
        PackStatus::NotSetUp
    );

    // Remove recording-notes: now the shared model, engine, and kit files should be removed.
    let rm2 = remove_pack(&opts.data_dir, "recording-notes").unwrap();
    assert!(rm2.was_installed);
    assert!(rm2.kept_shared_files.is_empty());
    assert!(rm2.removed_files.iter().any(|p| p == &model_file));
    assert!(
        !model_file.exists(),
        "shared model should be removed once no pack needs it"
    );

    // User files, sessions, and config must never be touched.
    assert!(user_note.is_file());
    assert!(session_file.is_file());
    assert!(config_file.is_file());
    assert!(load_registry(&opts.data_dir).unwrap().packs.is_empty());
}

#[test]
fn refuses_when_disk_space_is_too_small() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    // Only 100 MiB free — below SPACE_HEADROOM_BYTES (256 MiB) + pack disk need.
    let host = FakePackHost::with_fake_downloads(100 * 1024 * 1024);
    let hw = hw_no_gpu_32gb();
    let pack = get_pack("private-chat").unwrap();

    let plan = plan_pack(&host, &pack, &hw, &opts).unwrap();
    assert!(!plan.can_apply());
    let refusal = plan.refusal.as_ref().expect("expected disk space refusal");
    assert!(
        refusal.to_ascii_lowercase().contains("disk space"),
        "expected plain disk space refusal, got: {refusal}"
    );

    let err = apply_pack(&host, &plan, None, |_| {}).unwrap_err();
    assert!(matches!(err, PackError::Refused(_)));
    assert!(
        host.engine.http.calls().is_empty(),
        "must not download anything when disk is too small"
    );
}

#[test]
fn suggested_plugins_are_never_silently_added_and_paid_chat_downloads_nothing() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let host = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    let hw = hw_no_gpu_32gb();

    // Paid chat: nothing downloaded.
    let paid = get_pack("paid-chat").unwrap();
    let paid_plan = plan_pack(&host, &paid, &hw, &opts).unwrap();
    assert!(paid_plan.can_apply());
    assert_eq!(paid_plan.total_download_bytes, 0);
    let paid_rep = apply_pack(&host, &paid_plan, None, |_| {}).unwrap();
    assert!(paid_rep.completed);
    assert!(host.engine.http.calls().is_empty());

    // Coding helper: suggests github and context7, but never creates integrations.json.
    let coding = get_pack("coding-helper").unwrap();
    assert!(!coding.suggested_plugins.is_empty());
    let coding_plan = plan_pack(&host, &coding, &hw, &opts).unwrap();
    assert_eq!(coding_plan.suggested_plugins, coding.suggested_plugins);
    let coding_rep = apply_pack(&host, &coding_plan, None, |_| {}).unwrap();
    assert!(coding_rep.completed);
    assert!(
        !opts.data_dir.join(eva_plugins::STORE_FILE).exists(),
        "suggested plugins must never be silently added to integrations.json"
    );
}

#[test]
fn progress_never_decreases_over_multi_file_engine_and_handles_unknown_total() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let hw = hw_no_gpu_32gb();
    let pack = get_pack("private-chat").unwrap();

    // Build an engine with 3 separate archive assets so progress spans multiple engine files + model.
    let zip1 = build_stored_zip(&[("llama-server", b"#!/bin/sh\necho part1\n")]);
    let zip2 = build_stored_zip(&[("libhelper-a.so", &[b'a'; 2048])]);
    let zip3 = build_stored_zip(&[("libhelper-b.so", &[b'b'; 4096])]);

    let asset1 = Asset::new(
        LLAMA_REPO,
        LLAMA_TAG,
        "fake-llama-part1.zip",
        LLAMA_TARGET,
        sha256_hex(&zip1),
        zip1.len() as u64,
    );
    let asset2 = Asset::new(
        LLAMA_REPO,
        LLAMA_TAG,
        "fake-llama-part2.zip",
        LLAMA_TARGET,
        sha256_hex(&zip2),
        zip2.len() as u64,
    );
    let asset3 = Asset::new(
        LLAMA_REPO,
        LLAMA_TAG,
        "fake-llama-part3.zip",
        LLAMA_TARGET,
        sha256_hex(&zip3),
        zip3.len() as u64,
    );

    let mut host = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    host.engine_catalog.llama.insert(
        (System::Linux, EngineBackend::Cpu),
        vec![asset1.clone(), asset2.clone(), asset3.clone()],
    );
    host.engine.http.insert(asset1.download_url(), zip1);
    host.engine.http.insert(asset2.download_url(), zip2);
    host.engine.http.insert(asset3.download_url(), zip3);

    let plan = plan_pack(&host, &pack, &hw, &opts).unwrap();
    assert!(!plan.total_download_unknown);
    assert!(plan.total_download_bytes > 0);

    let mut overall_done_series = Vec::new();
    let report = apply_pack(&host, &plan, None, |ev| {
        assert_eq!(ev.overall_total, TotalBytes::Known(plan.total_download_bytes));
        overall_done_series.push(ev.overall_done_bytes);
    })
    .unwrap();
    assert!(report.completed);
    assert!(overall_done_series.len() >= 4);

    // Overall progress must never decrease across all files and steps.
    for pair in overall_done_series.windows(2) {
        assert!(
            pair[1] >= pair[0],
            "overall_done_bytes jumped backwards: {} -> {} (series: {:?})",
            pair[0],
            pair[1],
            overall_done_series
        );
    }
    assert_eq!(
        *overall_done_series.last().unwrap(),
        plan.total_download_bytes
    );

    // Unknown total: a catalog model file with bytes == 0 (unknown before download)
    // marks total_download_unknown on the plan and TotalBytes::Unknown during apply.
    let tmp_unk = TempDir::new().unwrap();
    let opts_unk = PackOptions::new(tmp_unk.path());
    let mut host_unk = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    {
        let cat = host_unk.model_catalog.as_mut().unwrap();
        cat.entries[0].files[0].bytes = 0;
        cat.entries[0].download_bytes = 0;
    }

    let plan_unk = plan_pack(&host_unk, &pack, &hw, &opts_unk).unwrap();
    assert!(plan_unk.total_download_unknown);
    let mut saw_unknown = false;
    let rep_unk = apply_pack(&host_unk, &plan_unk, None, |ev| {
        if ev.overall_total == TotalBytes::Unknown {
            saw_unknown = true;
            assert_eq!(
                serde_json::to_value(ev.overall_total).unwrap(),
                serde_json::json!("unknown")
            );
        }
        assert!(
            ev.seconds_left.is_none(),
            "cannot estimate seconds_left when total size is unknown"
        );
    })
    .unwrap();
    assert!(rep_unk.completed);
    assert!(saw_unknown);
}

#[test]
fn seconds_left_is_absent_before_five_seconds_and_present_after_during_downloads_only() {
    struct ClockPackHost {
        inner: FakePackHost,
        clock: Mutex<Instant>,
    }

    impl ClockPackHost {
        fn advance(&self, secs: u64) {
            let mut guard = self.clock.lock().unwrap();
            *guard += Duration::from_secs(secs);
        }
    }

    impl PackHost for ClockPackHost {
        fn engine_host(&self) -> &dyn EngineHost {
            self.inner.engine_host()
        }
        fn http_client(&self) -> &dyn HttpClient {
            self.inner.http_client()
        }
        fn disk_space(&self) -> &dyn DiskSpace {
            self.inner.disk_space()
        }
        fn catalog_fs(&self) -> &dyn CatalogFs {
            self.inner.catalog_fs()
        }
        fn model_catalog(&self) -> Result<Catalog, PackError> {
            self.inner.model_catalog()
        }
        fn engine_catalog(&self) -> AssetCatalog {
            self.inner.engine_catalog()
        }
        fn download_registry(&self) -> Option<&DownloadRegistry> {
            self.inner.download_registry()
        }
        fn now(&self) -> Instant {
            *self.clock.lock().unwrap()
        }
    }

    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let hw = hw_no_gpu_32gb();
    let pack = get_pack("private-chat").unwrap();

    // Three engine assets so we get deterministic download events across assets.
    let zip1 = build_stored_zip(&[("llama-server", b"#!/bin/sh\necho a1\n")]);
    let zip2 = build_stored_zip(&[("part2.dat", &[b'2'; 4096])]);
    let zip3 = build_stored_zip(&[("part3.dat", &[b'3'; 4096])]);

    let asset1 = Asset::new(
        LLAMA_REPO,
        LLAMA_TAG,
        "clock-part1.zip",
        LLAMA_TARGET,
        sha256_hex(&zip1),
        zip1.len() as u64,
    );
    let asset2 = Asset::new(
        LLAMA_REPO,
        LLAMA_TAG,
        "clock-part2.zip",
        LLAMA_TARGET,
        sha256_hex(&zip2),
        zip2.len() as u64,
    );
    let asset3 = Asset::new(
        LLAMA_REPO,
        LLAMA_TAG,
        "clock-part3.zip",
        LLAMA_TARGET,
        sha256_hex(&zip3),
        zip3.len() as u64,
    );

    let mut inner = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    inner.engine_catalog.llama.insert(
        (System::Linux, EngineBackend::Cpu),
        vec![asset1.clone(), asset2.clone(), asset3.clone()],
    );
    inner.engine.http.insert(asset1.download_url(), zip1);
    inner.engine.http.insert(asset2.download_url(), zip2);
    inner.engine.http.insert(asset3.download_url(), zip3);

    let host = ClockPackHost {
        inner,
        clock: Mutex::new(Instant::now()),
    };

    let plan = plan_pack(&host, &pack, &hw, &opts).unwrap();
    let mut download_event_num = 0usize;
    let mut saw_none_before_5s = false;
    let mut saw_some_after_5s = false;

    let report = apply_pack(&host, &plan, None, |ev| {
        if ev.phase == "download" || ev.phase == "downloading" {
            download_event_num += 1;
            if download_event_num <= 2 {
                // At 0s and 2s (< 5s), seconds_left must be absent.
                assert!(
                    ev.seconds_left.is_none(),
                    "seconds_left must be absent before 5s, got {:?} on event #{download_event_num}",
                    ev.seconds_left
                );
                saw_none_before_5s = true;
                host.advance(2); // after event 1 -> 2s, after event 2 -> 4s
            } else if download_event_num == 3 {
                // Still at 4s (< 5s).
                assert!(ev.seconds_left.is_none());
                host.advance(2); // now 6s (>= 5s)
            } else {
                // At >= 6s with measured bytes > 0, seconds_left must be present.
                if ev.overall_done_bytes > 0 {
                    assert!(
                        ev.seconds_left.is_some(),
                        "seconds_left must be present after >= 5s of downloading: {ev:?}"
                    );
                    saw_some_after_5s = true;
                }
            }
        } else {
            // Non-download phases must never carry seconds_left.
            assert!(
                ev.seconds_left.is_none(),
                "non-download phase '{}' must not have seconds_left: {:?}",
                ev.phase,
                ev.seconds_left
            );
        }
    })
    .unwrap();

    assert!(report.completed);
    assert!(saw_none_before_5s);
    assert!(saw_some_after_5s);
}

#[test]
fn repair_after_hand_deleted_or_corrupted_file_without_redownloading_intact_files() {
    let tmp = TempDir::new().unwrap();
    let opts = PackOptions::new(tmp.path());
    let hw = hw_no_gpu_32gb();
    let pack = get_pack("private-chat").unwrap();

    // Give the small model two files so we can keep one intact and delete/corrupt the other.
    let part_a = b"intact-model-shard-A-contents-0123456789".to_vec();
    let part_b = b"repair-model-shard-B-contents-abcdefghij".to_vec();
    let sha_a = sha256_hex(&part_a);
    let sha_b = sha256_hex(&part_b);
    let url_a = format!(
        "{}/demo-org/demo-small/resolve/main/shard-a.bin",
        eva_catalog::DEFAULT_HUB
    );
    let url_b = format!(
        "{}/demo-org/demo-small/resolve/main/shard-b.bin",
        eva_catalog::DEFAULT_HUB
    );

    let mut host = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    host.engine.http.insert(url_a, part_a.clone());
    host.engine.http.insert(url_b, part_b.clone());
    let cat = host.model_catalog.as_mut().unwrap();
    cat.entries[0].files = vec![
        CatalogFile {
            repo: "demo-org/demo-small".to_string(),
            revision: "main".to_string(),
            path: "shard-a.bin".to_string(),
            name: "shard-a.bin".to_string(),
            bytes: part_a.len() as u64,
            sha256: Some(sha_a),
            role: FileRole::Weights,
        },
        CatalogFile {
            repo: "demo-org/demo-small".to_string(),
            revision: "main".to_string(),
            path: "shard-b.bin".to_string(),
            name: "shard-b.bin".to_string(),
            bytes: part_b.len() as u64,
            sha256: Some(sha_b),
            role: FileRole::Weights,
        },
    ];
    cat.entries[0].download_bytes = (part_a.len() + part_b.len()) as u64;

    // Initial full setup.
    let plan1 = plan_pack(&host, &pack, &hw, &opts).unwrap();
    let rep1 = apply_pack(&host, &plan1, None, |_| {}).unwrap();
    assert!(rep1.completed);
    assert_eq!(host.engine.http.count_for("fake-llama-cpu.zip"), 1);
    assert_eq!(host.engine.http.count_for("shard-a.bin"), 1);
    assert_eq!(host.engine.http.count_for("shard-b.bin"), 1);

    let model_dir = opts.models_dir.join("demo-org--demo-small");
    let file_a = model_dir.join("shard-a.bin");
    let file_b = model_dir.join("shard-b.bin");
    assert!(file_a.is_file());
    assert!(file_b.is_file());

    // 1. Delete shard-b.bin by hand.
    fs::remove_file(&file_b).unwrap();
    let states_deleted = list_packs(&host, &hw, &opts).unwrap();
    let status_deleted = &states_deleted
        .iter()
        .find(|s| s.pack.id == "private-chat")
        .unwrap()
        .status;
    assert!(
        matches!(status_deleted, PackStatus::PartlySetUp { missing } if !missing.is_empty()),
        "expected PartlySetUp after hand-deleting shard-b.bin, got {status_deleted:?}"
    );

    // Re-plan and repair: must download only shard-b.bin, NOT engine or shard-a.bin.
    let plan_repair1 = plan_pack(&host, &pack, &hw, &opts).unwrap();
    assert!(plan_repair1.steps[0].done, "engine should remain done");
    assert!(!plan_repair1.steps[1].done, "model step should need repair");
    assert_eq!(plan_repair1.total_download_bytes, part_b.len() as u64);
    let rep_repair1 = apply_pack(&host, &plan_repair1, None, |_| {}).unwrap();
    assert!(rep_repair1.completed);
    assert_eq!(host.engine.http.count_for("fake-llama-cpu.zip"), 1);
    assert_eq!(host.engine.http.count_for("shard-a.bin"), 1);
    assert_eq!(host.engine.http.count_for("shard-b.bin"), 2);

    // 2. Corrupt shard-b.bin in place (same byte length, wrong SHA-256).
    let mut bad_bytes = part_b.clone();
    bad_bytes[0] ^= 0xFF;
    fs::write(&file_b, &bad_bytes).unwrap();
    let states_corrupt = list_packs(&host, &hw, &opts).unwrap();
    let status_corrupt = &states_corrupt
        .iter()
        .find(|s| s.pack.id == "private-chat")
        .unwrap()
        .status;
    assert!(
        matches!(status_corrupt, PackStatus::PartlySetUp { missing } if !missing.is_empty()),
        "expected PartlySetUp after checksum mismatch on shard-b.bin, got {status_corrupt:?}"
    );

    let plan_repair2 = plan_pack(&host, &pack, &hw, &opts).unwrap();
    let rep_repair2 = apply_pack(&host, &plan_repair2, None, |_| {}).unwrap();
    assert!(rep_repair2.completed);
    assert_eq!(fs::read(&file_b).unwrap(), part_b);
    assert_eq!(host.engine.http.count_for("fake-llama-cpu.zip"), 1);
    assert_eq!(host.engine.http.count_for("shard-a.bin"), 1);
    assert_eq!(host.engine.http.count_for("shard-b.bin"), 3);

    // Ready again once repaired.
    let states_final = list_packs(&host, &hw, &opts).unwrap();
    assert_eq!(
        states_final
            .iter()
            .find(|s| s.pack.id == "private-chat")
            .unwrap()
            .status,
        PackStatus::Ready
    );
}

#[test]
fn existing_local_model_skips_downloads_and_paid_lane_gates_paid_chat_readiness() {
    let tmp = TempDir::new().unwrap();
    let host = FakePackHost::with_fake_downloads(50 * 1024 * 1024 * 1024);
    let hw = hw_no_gpu_32gb();

    let existing = ExistingLocalModel {
        label: "Local server on port 11434".to_string(),
        address: "http://127.0.0.1:11434".to_string(),
        model: "qwen2.5-coder".to_string(),
    };
    let opts_existing = PackOptions::new(tmp.path()).with_existing_local_model(existing.clone());
    let coding = get_pack("coding-helper").unwrap();

    // Plan uses the already-answering model with no engine or model download steps.
    let plan = plan_pack(&host, &coding, &hw, &opts_existing).unwrap();
    assert!(plan.can_apply());
    assert_eq!(plan.total_download_bytes, 0);
    assert!(plan
        .steps
        .iter()
        .all(|s| !matches!(s.kind, StepKind::Engine { .. } | StepKind::Model { .. })));
    let expected_note =
        "Uses the model already answering on this computer: Local server on port 11434";
    assert_eq!(
        plan.local_model,
        LocalModelOutcome::ExistingServer {
            label: existing.label.clone(),
            address: existing.address.clone(),
            model: existing.model.clone(),
            note: expected_note.to_string(),
        }
    );
    assert!(plan
        .steps
        .iter()
        .any(|s| s.description == expected_note));

    // Apply completes with 0 HTTP calls and reports Ready.
    let rep = apply_pack(&host, &plan, None, |_| {}).unwrap();
    assert!(rep.completed);
    assert!(host.engine.http.calls().is_empty());
    let states = list_packs(&host, &hw, &opts_existing).unwrap();
    assert_eq!(
        states
            .iter()
            .find(|s| s.pack.id == "coding-helper")
            .unwrap()
            .status,
        PackStatus::Ready
    );

    // Downloading the pack's own model stays possible on request via force_own_model(true).
    let opts_force = opts_existing.clone().with_force_own_model(true);
    let forced_plan = plan_pack(&host, &coding, &hw, &opts_force).unwrap();
    assert!(forced_plan.total_download_bytes > 0);
    assert!(forced_plan
        .steps
        .iter()
        .any(|s| matches!(s.kind, StepKind::Engine { .. })));
    assert!(forced_plan
        .steps
        .iter()
        .any(|s| matches!(s.kind, StepKind::Model { .. })));

    // Paid chat readiness depends on whether a paid model account lane exists.
    let paid = get_pack("paid-chat").unwrap();
    let opts_no_paid = PackOptions::new(tmp.path()).with_paid_lane(false);
    let paid_plan = plan_pack(&host, &paid, &hw, &opts_no_paid).unwrap();
    let paid_rep = apply_pack(&host, &paid_plan, None, |_| {}).unwrap();
    assert!(paid_rep.completed);

    let states_no_paid = list_packs(&host, &hw, &opts_no_paid).unwrap();
    assert_eq!(
        states_no_paid
            .iter()
            .find(|s| s.pack.id == "paid-chat")
            .unwrap()
            .status,
        PackStatus::PartlySetUp {
            missing: vec!["Add a paid model account in Settings".to_string()],
        }
    );

    let opts_with_paid = PackOptions::new(tmp.path()).with_paid_lane(true);
    let states_with_paid = list_packs(&host, &hw, &opts_with_paid).unwrap();
    assert_eq!(
        states_with_paid
            .iter()
            .find(|s| s.pack.id == "paid-chat")
            .unwrap()
            .status,
        PackStatus::Ready
    );
}

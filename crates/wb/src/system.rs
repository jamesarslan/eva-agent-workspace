//! Native cross-OS System RAM, GPU VRAM, loopback LLM endpoint probe, and RAM Admission Guard.

use std::net::{SocketAddr, TcpStream};
use std::path::Path;
#[cfg(unix)]
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct MemorySnapshot {
    pub total_ram_gb: f64,
    pub available_ram_gb: f64,
    pub used_ram_gb: f64,
    pub used_pct: f64,
    pub gpu_name: String,
    pub vram_total_gb: f64,
    pub vram_free_gb: f64,
    pub vram_used_gb: f64,
    pub cpu_cores: usize,
    pub os: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct EndpointInfo {
    pub url: String,
    pub port: u16,
    pub kind: String,
    pub models: Vec<String>,
    pub latency_ms: u64,
}

pub const LOOPBACK_PORTS: [(u16, &str); 14] = [
    (8080, "llama.cpp"),
    (8081, "llama.cpp / secondary"),
    (10521, "Qwen3.8 Pi LoRA"),
    (10532, "Strata / Workbench"),
    (11434, "Ollama"),
    (1234, "LM Studio"),
    (8000, "vLLM / SGLang"),
    (8001, "vLLM alt"),
    (5000, "TabbyAPI"),
    (18080, "Workbench CLI llama.cpp"),
    (30000, "SGLang"),
    (8888, "MLX / custom"),
    (9292, "llama-swap"),
    (7860, "Local API"),
];

pub fn snapshot_memory() -> MemorySnapshot {
    memory_snapshot(read_os_ram_gb())
}

fn memory_snapshot((total_gb, avail_gb): (f64, f64)) -> MemorySnapshot {
    let used_gb = (total_gb - avail_gb).max(0.0);
    let used_pct = if total_gb > 0.0 {
        ((used_gb / total_gb) * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let (gpu_name, vram_total, vram_used, vram_free) = detect_gpu();
    let cpu_cores = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    MemorySnapshot {
        total_ram_gb: (total_gb * 10.0).round() / 10.0,
        available_ram_gb: (avail_gb * 10.0).round() / 10.0,
        used_ram_gb: (used_gb * 10.0).round() / 10.0,
        used_pct: (used_pct * 10.0).round() / 10.0,
        gpu_name,
        vram_total_gb: (vram_total * 10.0).round() / 10.0,
        vram_free_gb: (vram_free * 10.0).round() / 10.0,
        vram_used_gb: (vram_used * 10.0).round() / 10.0,
        cpu_cores,
        os: format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
    }
}

#[cfg(target_os = "windows")]
fn read_os_ram_gb() -> (f64, f64) {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut st = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut st) };
    if ok != 0 && st.ull_total_phys > 0 {
        let gib = 1024.0 * 1024.0 * 1024.0;
        return (st.ull_total_phys as f64 / gib, st.ull_avail_phys as f64 / gib);
    }
    (0.0, 0.0)
}

/// /proc/meminfo can report host memory inside a container. Respect the
/// tightest remaining allowance across visible cgroup v2 parents.
#[cfg(any(target_os = "linux", test))]
fn cgroup_headroom(
    host: (u64, u64),
    group: &str,
    read: impl Fn(&Path) -> Option<String>,
) -> (u64, u64) {
    use std::path::Component;
    let root = Path::new("/sys/fs/cgroup");
    let Some(relative) = group.lines().find_map(|line| line.strip_prefix("0::/")) else {
        return host;
    };
    let relative = Path::new(relative);
    if relative.components().any(|c| !matches!(c, Component::Normal(_))) {
        return (host.0, 0);
    }
    let (mut capacity, mut free) = host;
    let leaf = root.join(relative);
    for directory in leaf.ancestors().take_while(|p| p.starts_with(root)) {
        let Some(limit) = read(&directory.join("memory.max")) else { continue };
        if limit.trim() == "max" {
            continue;
        }
        let Ok(limit) = limit.trim().parse::<u64>() else { return (capacity, 0) };
        let used = read(&directory.join("memory.current"))
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(limit);
        capacity = capacity.min(limit);
        free = free.min(limit.saturating_sub(used));
    }
    (capacity, free.min(capacity))
}

#[cfg(target_os = "linux")]
fn read_os_ram_gb() -> (f64, f64) {
    let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let bytes = |key: &str| {
        info.lines().find_map(|s| s.strip_prefix(key))
            .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0).saturating_mul(1024)
    };
    let host = (bytes("MemTotal:"), bytes("MemAvailable:"));
    let group = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let (total, available) = cgroup_headroom(host, &group, |p| std::fs::read_to_string(p).ok());
    let gib = 1024.0 * 1024.0 * 1024.0;
    (total as f64 / gib, available.min(total) as f64 / gib)
}

#[cfg(target_os = "macos")]
fn read_os_ram_gb() -> (f64, f64) {
    let total_bytes: u64 = Command::new("/usr/sbin/sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0);
    let total_gb = total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    // Parse vm_stat free + inactive pages for realistic macOS available RAM
    let avail_gb = Command::new("/usr/bin/vm_stat")
        .output()
        .ok()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            let mut page_size: f64 = 16384.0;
            let mut pages: f64 = 0.0;
            for line in s.lines() {
                if let Some(idx) = line.find("page size of ") {
                    let tail = &line[idx + 13..];
                    if let Some(ps) = tail.split_whitespace().next().and_then(|v| v.parse::<f64>().ok()) {
                        page_size = ps;
                    }
                }
                if line.starts_with("Pages free:") || line.starts_with("Pages inactive:") || line.starts_with("Pages speculative:") {
                    if let Some(num) = line.split(':').nth(1) {
                        let cleaned = num.trim().trim_end_matches('.');
                        if let Ok(v) = cleaned.parse::<f64>() {
                            pages += v;
                        }
                    }
                }
            }
            (pages * page_size) / (1024.0 * 1024.0 * 1024.0)
        })
        .unwrap_or(0.0);
    (total_gb, avail_gb.min(total_gb))
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
fn read_os_ram_gb() -> (f64, f64) {
    (0.0, 0.0)
}

fn detect_gpu() -> (String, f64, f64, f64) {
    if let Ok(out) = crate::background_command("nvidia-smi")
        .args(["--query-gpu=name,memory.total,memory.free", "--format=csv,noheader,nounits"])
        .stdin(std::process::Stdio::null())
        .output()
    {
        if out.status.success() {
            let txt = String::from_utf8_lossy(&out.stdout);
            if let Some(first) = txt.lines().next() {
                let parts: Vec<&str> = first.split(',').map(|s| s.trim()).collect();
                if parts.len() >= 3 {
                    let tot = parts[1].parse::<f64>().unwrap_or(0.0) / 1024.0;
                    let free = parts[2].parse::<f64>().unwrap_or(0.0) / 1024.0;
                    let used = (tot - free).max(0.0);
                    return (parts[0].to_string(), tot, used, free);
                }
            }
        }
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        let (tot, avail) = read_os_ram_gb();
        let used = (tot - avail).max(0.0);
        ("Apple GPU (shared memory)".into(), tot, used, avail)
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        #[cfg(target_os = "linux")]
        {
            if let Some((name, tot, used)) = detect_linux_drm_gpu(Path::new("/sys/class/drm")) {
                return (name, tot, used, (tot - used).max(0.0));
            }
        }
        ("CPU / Integrated".into(), 0.0, 0.0, 0.0)
    }
}

// Called only on Linux; its tests run on every system, so it is compiled everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn detect_linux_drm_gpu(drm_dir: &Path) -> Option<(String, f64, f64)> {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let entries = std::fs::read_dir(drm_dir).ok()?;
    let mut best: Option<(u64, String, f64, f64)> = None;

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        let Some(suffix) = name_str.strip_prefix("card") else {
            continue;
        };
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }

        let dev_dir = entry.path().join("device");
        let Ok(tot_s) = std::fs::read_to_string(dev_dir.join("mem_info_vram_total")) else {
            continue;
        };
        let Ok(total_bytes) = tot_s.trim().parse::<u64>() else {
            continue;
        };
        let total_gb = total_bytes as f64 / GIB;
        if total_gb <= 0.5 {
            continue;
        }

        let used_bytes = std::fs::read_to_string(dev_dir.join("mem_info_vram_used"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        let used_gb = (used_bytes as f64 / GIB).min(total_gb);

        let vendor_id = std::fs::read_to_string(dev_dir.join("vendor"))
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let (vendor_prefix, fallback_name) = match vendor_id.as_str() {
            "0x1002" => (Some("AMD"), "AMD Radeon"),
            "0x8086" => (Some("Intel"), "Intel GPU"),
            "0x10de" => (Some("NVIDIA"), "NVIDIA GPU"),
            _ => (None, "Discrete GPU"),
        };
        let product = std::fs::read_to_string(dev_dir.join("product_name"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let gpu_name = match (vendor_prefix, product) {
            (Some(v), Some(p)) => {
                if p.to_ascii_lowercase().contains(&v.to_ascii_lowercase()) {
                    p
                } else {
                    format!("{v} {p}")
                }
            }
            (None, Some(p)) => p,
            (_, None) => fallback_name.to_string(),
        };

        if best.as_ref().map_or(true, |(best_bytes, ..)| total_bytes > *best_bytes) {
            best = Some((total_bytes, gpu_name, total_gb, used_gb));
        }
    }

    best.map(|(_, name, tot, used)| (name, tot, used))
}

fn admits_ram(free: f64, threshold: f64) -> Result<bool, String> {
    if !threshold.is_finite() || threshold < 0.0 {
        return Err("RAM guard needs a finite, non-negative threshold".into());
    }
    Ok(free >= threshold)
}

pub fn preview_ram(threshold: f64) -> Result<(MemorySnapshot, bool), String> {
    let (total, free) = read_os_ram_gb();
    let ok = admits_ram(free, threshold)?;
    Ok((memory_snapshot((total, free)), ok))
}

/// Check headroom before starting work. A check does not reserve memory.
pub fn wait_for_ram_headroom(min_free_ram_gb: f64, max_wait_secs: u64) -> Result<MemorySnapshot, String> {
    let start = Instant::now();
    let budget = Duration::from_secs(max_wait_secs);
    loop {
        // Compare unrounded measurements. Rounding is for display only.
        let (total, free) = read_os_ram_gb();
        if admits_ram(free, min_free_ram_gb)? {
            return Ok(memory_snapshot((total, free)));
        }
        if total < min_free_ram_gb || start.elapsed() >= budget {
            let snap = memory_snapshot((total, free));
            return Err(format!(
                "RAM guard blocked launch: only {:.1} GB free (threshold {:.1} GB, {:.0}% of {:.1} GB used)",
                snap.available_ram_gb, min_free_ram_gb, snap.used_pct, snap.total_ram_gb
            ));
        }
        thread::sleep(Duration::from_millis(750).min(budget.saturating_sub(start.elapsed())));
    }
}

pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        const STILL_ACTIVE: u32 = 259;
        extern "system" {
            fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
            fn GetExitCodeProcess(handle: *mut c_void, exit_code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code: u32 = 0;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE
        }
    }
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let rc = unsafe { kill(pid as i32, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM (1) means the process exists but belongs to another user
        std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
}

/// Which PID namespace this process runs in, or an empty string when the system has no such
/// thing or it cannot be read. On Linux this is the link target of `/proc/self/ns/pid`, for
/// example `pid:[4026531836]`.
///
/// A process id only means something inside its own namespace: a program in a container cannot
/// see the process ids of the computer it runs on, so to that program every such id looks dead.
pub fn pid_namespace_id() -> String {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link("/proc/self/ns/pid")
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "linux"))]
    {
        String::new()
    }
}

/// Whether `pid` still belongs to a `wb` process (in `recorded_ns` when a namespace was stored).
/// Guards `wb stop` and `wb switch` against terminating another program that reused the pid.
pub fn is_wb_process(pid: u32, recorded_ns: &str) -> bool {
    if pid <= 1 || pid == std::process::id() {
        return false;
    }
    if !recorded_ns.is_empty() && recorded_ns != pid_namespace_id() {
        return false;
    }
    if !is_pid_alive(pid) {
        return false;
    }
    match process_comm(pid) {
        Some(comm) => is_wb_comm(&comm, own_exe_name().as_deref()),
        // Without /proc or `ps`, fall back so a live `wb` can still be stopped.
        None => true,
    }
}

fn own_exe_name() -> Option<String> {
    std::env::current_exe()
        .ok()?
        .file_name()?
        .to_str()
        .map(str::to_string)
}

fn is_wb_comm(comm: &str, own_name: Option<&str>) -> bool {
    let base = comm.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty() {
        return false;
    }
    if base.eq_ignore_ascii_case("wb") || base.eq_ignore_ascii_case("wb.exe") {
        return true;
    }
    own_name.is_some_and(|own| {
        let own_base = own.rsplit(['/', '\\']).next().unwrap_or(own);
        // Linux `/proc/<pid>/comm` truncates executable names to 15 bytes.
        base == own_base || (base.len() == 15 && own_base.starts_with(base))
    })
}

#[cfg(target_os = "linux")]
fn process_comm(pid: u32) -> Option<String> {
    match std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        Ok(s) => Some(s.trim().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => ps_comm(pid),
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_comm(pid: u32) -> Option<String> {
    ps_comm(pid)
}

#[cfg(unix)]
fn ps_comm(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "comm="])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else if !is_pid_alive(pid) {
        Some(String::new())
    } else {
        None
    }
}

#[cfg(not(unix))]
fn process_comm(_pid: u32) -> Option<String> {
    None
}

fn probe_one_loopback_port(port: u16, kind: &str) -> Option<EndpointInfo> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let t0 = Instant::now();
    if TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_err() {
        return None;
    }
    let url = format!("http://127.0.0.1:{port}/v1/models");
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(800)).build();
    let resp = agent.get(&url).call().ok()?;
    let val = resp.into_json::<serde_json::Value>().ok()?;
    let mut models = Vec::new();
    if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                models.push(id.to_string());
            }
        }
    }
    Some(EndpointInfo {
        url: format!("http://127.0.0.1:{port}/v1"),
        port,
        kind: kind.to_string(),
        models,
        latency_ms: t0.elapsed().as_millis() as u64,
    })
}

pub fn probe_loopback_ports(ports: &[(u16, &str)]) -> Vec<EndpointInfo> {
    let mut found = Vec::new();
    for &(port, kind) in ports {
        if let Some(ep) = probe_one_loopback_port(port, kind) {
            found.push(ep);
        }
    }
    found
}

pub fn probe_loopback_endpoints() -> Vec<EndpointInfo> {
    probe_loopback_ports(&LOOPBACK_PORTS)
}

pub fn default_local_auto_ports() -> Vec<u16> {
    if let Ok(raw) = std::env::var("WB_LOCAL_PORTS") {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
            return Vec::new();
        }
        return trimmed
            .split(',')
            .filter_map(|s| s.trim().parse::<u16>().ok())
            .collect();
    }
    LOOPBACK_PORTS.iter().map(|(p, _)| *p).collect()
}

pub fn resolve_local_auto_endpoint(ports: &[u16]) -> Result<EndpointInfo, String> {
    if ports.is_empty() {
        return Err(
            "No running local OpenAI-compatible model server found (no candidate ports configured). Start a local server or pass --local-url."
                .into(),
        );
    }
    for &port in ports {
        let kind = LOOPBACK_PORTS
            .iter()
            .find(|(p, _)| *p == port)
            .map(|(_, k)| *k)
            .unwrap_or("Local API");
        if let Some(ep) = probe_one_loopback_port(port, kind) {
            return Ok(ep);
        }
    }
    let port_list = ports
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "No running local OpenAI-compatible model server found on loopback ports [{port_list}]. Start a local server (e.g. llama.cpp, Ollama, LM Studio, vLLM) or pass --local-url."
    ))
}

pub fn resolve_default_local_auto_endpoint() -> Result<EndpointInfo, String> {
    let ports = default_local_auto_ports();
    resolve_local_auto_endpoint(&ports)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_positive_os_memory_and_passes_guard() {
        let snap = snapshot_memory();
        assert!(snap.total_ram_gb > 0.5);
        assert!(snap.cpu_cores >= 1);
        assert!(wait_for_ram_headroom(0.05, 1).is_ok());
    }

    #[test]
    fn cgroup_limits_respect_parent_pressure_and_missing_usage() {
        let simulated = |path: &Path| {
            let relative = path.strip_prefix("/sys/fs/cgroup").unwrap();
            [
                ("memory.max", "max"),
                ("jobs/memory.max", "8000"),
                ("jobs/memory.current", "7800"),
                ("jobs/worker/memory.max", "4000"),
                ("jobs/worker/memory.current", "1200"),
                ("unknown/memory.max", "1000"),
                ("full/memory.max", "1000"),
                ("full/memory.current", "1100"),
            ].iter().find(|(name, _)| relative == Path::new(name))
                .map(|(_, v)| v.to_string())
        };
        let host = (32000, 9000);
        assert_eq!(cgroup_headroom(host, "0::/jobs/worker", simulated), (4000, 200));
        assert_eq!(cgroup_headroom(host, "0::/unknown", simulated), (1000, 0));
        assert_eq!(cgroup_headroom(host, "0::/full", simulated), (1000, 0));
        assert_eq!(cgroup_headroom(host, "0::/", simulated), host);
        assert_eq!(cgroup_headroom(host, "0::/../../host", simulated), (32000, 0));
        assert_eq!(cgroup_headroom(host, "0::/", |p| {
            Some(if p.ends_with("memory.max") { "4096" } else { "3072" }.into())
        }), (4096, 1024));
        assert_eq!(admits_ram(1.96, 2.0), Ok(false));
        assert_eq!(admits_ram(2.0, 2.0), Ok(true));
        for value in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(preview_ram(value).is_err());
            assert!(wait_for_ram_headroom(value, 0).is_err());
        }
    }

    #[test]
    fn ram_guard_rejects_impossible_threshold() {
        let res = wait_for_ram_headroom(999999.0, 0);
        assert!(res.is_err());
    }

    #[test]
    fn pid_liveness_check_works() {
        assert!(is_pid_alive(std::process::id()));
        assert!(!is_pid_alive(0));
    }

    #[test]
    fn wb_process_check_rejects_reused_pids_and_foreign_namespaces() {
        assert!(is_wb_comm("wb", None));
        assert!(is_wb_comm("/usr/local/bin/wb", None));
        assert!(is_wb_comm("C:\\tools\\wb.exe", None));
        assert!(is_wb_comm("workbench_cli-a", Some("workbench_cli-abcdef123456")));
        assert!(!is_wb_comm("", None));
        assert!(!is_wb_comm("sleep", Some("wb")));
        assert!(!is_wb_comm("/bin/sleep", Some("wb")));

        assert!(!is_wb_process(0, ""));
        assert!(!is_wb_process(1, ""));
        assert!(!is_wb_process(std::process::id(), ""));

        #[cfg(unix)]
        {
            let mut child = Command::new("sleep")
                .arg("30")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            assert!(
                !is_wb_process(child.id(), ""),
                "a non-wb process must not pass the wb ownership check"
            );
            assert!(!is_wb_process(child.id(), "pid:[9999999999]"));
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    #[test]
    fn pid_namespace_id_is_stable_and_named_on_linux() {
        let ns = pid_namespace_id();
        assert_eq!(ns, pid_namespace_id());
        #[cfg(target_os = "linux")]
        if std::path::Path::new("/proc/self/ns/pid").exists() {
            assert!(ns.starts_with("pid:[") && ns.ends_with(']'), "unexpected namespace name: {ns}");
        }
        #[cfg(not(target_os = "linux"))]
        assert!(ns.is_empty());
    }

    fn make_temp_drm_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wb-drm-test-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn drm_detects_single_amd_card() {
        let dir = make_temp_drm_dir("single-amd");
        let dev = dir.join("card1").join("device");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("vendor"), "0x1002\n").unwrap();
        std::fs::write(dev.join("mem_info_vram_total"), format!("{}\n", 16u64 * 1024 * 1024 * 1024)).unwrap();
        std::fs::write(dev.join("mem_info_vram_used"), format!("{}\n", 2u64 * 1024 * 1024 * 1024)).unwrap();

        let got = detect_linux_drm_gpu(&dir).expect("should detect AMD card");
        assert_eq!(got.0, "AMD Radeon");
        assert!((got.1 - 16.0).abs() < 0.01);
        assert!((got.2 - 2.0).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drm_picks_amd_over_intel() {
        let dir = make_temp_drm_dir("intel-and-amd");
        let intel = dir.join("card0").join("device");
        std::fs::create_dir_all(&intel).unwrap();
        std::fs::write(intel.join("vendor"), "0x8086\n").unwrap();
        std::fs::write(intel.join("mem_info_vram_total"), format!("{}\n", 1u64 * 1024 * 1024 * 1024)).unwrap();
        std::fs::write(intel.join("mem_info_vram_used"), format!("{}\n", 256u64 * 1024 * 1024)).unwrap();

        let amd = dir.join("card1").join("device");
        std::fs::create_dir_all(&amd).unwrap();
        std::fs::write(amd.join("vendor"), "0x1002\n").unwrap();
        std::fs::write(amd.join("product_name"), "Radeon RX 9070 XT\n").unwrap();
        std::fs::write(amd.join("mem_info_vram_total"), format!("{}\n", 16u64 * 1024 * 1024 * 1024)).unwrap();
        std::fs::write(amd.join("mem_info_vram_used"), format!("{}\n", 2u64 * 1024 * 1024 * 1024)).unwrap();

        let got = detect_linux_drm_gpu(&dir).expect("AMD card should win");
        assert_eq!(got.0, "AMD Radeon RX 9070 XT");
        assert!((got.1 - 16.0).abs() < 0.01);
        assert!((got.2 - 2.0).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drm_skips_connector_only_tree() {
        let dir = make_temp_drm_dir("connectors-only");
        for conn in ["card1-DP-1", "card1-HDMI-A-1", "renderD128"] {
            let dev = dir.join(conn).join("device");
            std::fs::create_dir_all(&dev).unwrap();
            std::fs::write(dev.join("vendor"), "0x1002\n").unwrap();
            std::fs::write(dev.join("mem_info_vram_total"), format!("{}\n", 16u64 * 1024 * 1024 * 1024)).unwrap();
        }
        assert!(detect_linux_drm_gpu(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn drm_handles_unreadable_files_without_panic() {
        let dir = make_temp_drm_dir("unreadable");
        // card0: mem_info_vram_total is a directory (unreadable as file)
        let c0 = dir.join("card0").join("device");
        std::fs::create_dir_all(c0.join("mem_info_vram_total")).unwrap();
        // card1: non-numeric content
        let c1 = dir.join("card1").join("device");
        std::fs::create_dir_all(&c1).unwrap();
        std::fs::write(c1.join("vendor"), "0x1002\n").unwrap();
        std::fs::write(c1.join("mem_info_vram_total"), "not-a-number\n").unwrap();
        // card2: tiny integrated carveout (<= 0.5 GiB)
        let c2 = dir.join("card2").join("device");
        std::fs::create_dir_all(&c2).unwrap();
        std::fs::write(c2.join("vendor"), "0x1002\n").unwrap();
        std::fs::write(c2.join("mem_info_vram_total"), format!("{}\n", 256u64 * 1024 * 1024)).unwrap();

        assert!(detect_linux_drm_gpu(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

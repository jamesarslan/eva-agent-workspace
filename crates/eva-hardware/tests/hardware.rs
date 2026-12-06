use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use eva_hardware::{
    detect_with, fit, hardware_legacy, linux_gpus, merge_gpus, nvidia_smi_gpus,
    parse_proc_cpuinfo, parse_reg_query_cpu_name, parse_reg_query_display_class,
    parse_sysctl_wired_limit_mb, pci_name, primary_gpu, query_nvidia_smi, registry_gpus,
    run_command, summarise, Backend, CommandOutput, FitVerdict, GpuInfo, GpuSource, GpuVendor,
    HardwareCache, HardwareInfo, HardwareSummary, MemoryKind, OsKind, RegistryRow, RegistryValue,
    SystemProbe, WorkingSetSource, DISPLAY_CLASS, GIB, NVIDIA_SMI_ARGS, NVIDIA_SMI_TIMEOUT,
    WSL_NVIDIA_SMI,
};

const PCI_DB: &str = concat!(
    "#\n#\tList of PCI ID's\n#\n",
    "1002  Advanced Micro Devices, Inc. [AMD/ATI]\n",
    "\t7550  Navi 48 [Radeon RX 9070/9070 XT/9070 GRE]\n",
    "\t\t1002 0b36  Radeon RX 9070 XT\n",
    "10de  NVIDIA Corporation\n",
    "\t2b85  GB202 [GeForce RTX 5090]\n",
    "\t2c02  GB203GL\n",
    "8086  Intel Corporation\n",
    "\ta780  Raptor Lake-S GT1 [UHD Graphics 770]\n",
);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "eva-hw-test-{prefix}-{}-{id}",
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

fn write_card(
    tmp: &Path,
    name: &str,
    pci_id: Option<&str>,
    driver: Option<&str>,
    total: Option<u64>,
    used: Option<u64>,
) {
    let device = tmp.join("drm").join(name).join("device");
    fs::create_dir_all(&device).expect("create card device dir");
    let mut lines = vec!["PCI_SLOT_NAME=0000:03:00.0".to_string()];
    if let Some(d) = driver {
        lines.insert(0, format!("DRIVER={d}"));
    }
    if let Some(p) = pci_id {
        lines.push(format!("PCI_ID={p}"));
    }
    fs::write(device.join("uevent"), format!("{}\n", lines.join("\n"))).expect("write uevent");
    if let Some(t) = total {
        fs::write(device.join("mem_info_vram_total"), format!("{t}\n")).expect("write total");
    }
    if let Some(u) = used {
        fs::write(device.join("mem_info_vram_used"), format!("{u}\n")).expect("write used");
    }
}

fn write_pci_db(tmp: &Path) -> Vec<PathBuf> {
    let path = tmp.join("pci.ids");
    fs::write(&path, PCI_DB).expect("write pci.ids");
    vec![path]
}

fn gpu(
    vendor: GpuVendor,
    name: &str,
    memory: Option<f64>,
    free: Option<f64>,
    source: GpuSource,
) -> GpuInfo {
    GpuInfo::new(vendor, name, memory, free, source, None, None)
}

fn computer(gpus: Vec<GpuInfo>) -> HardwareInfo {
    summarise(
        OsKind::Linux,
        "x86_64",
        "Test CPU",
        8,
        64.0,
        40.0,
        gpus,
        false,
        None,
        None,
    )
}

fn reg_row(entries: &[(&str, RegistryValue)]) -> RegistryRow {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

struct FakeProbe {
    os: OsKind,
    arch: String,
    ram_bytes: Option<(u64, u64)>,
    cpu_name: String,
    cpu_cores: usize,
    which_map: HashMap<String, String>,
    files: HashSet<PathBuf>,
    env_map: HashMap<String, String>,
    cmd_output: CommandOutput,
    linux_gpus_override: Option<Vec<GpuInfo>>,
    registry_rows_data: Vec<RegistryRow>,
    metal_working_set: Option<u64>,
    calls: Mutex<Vec<(Vec<String>, Duration)>>,
    linux_gpus_called: AtomicUsize,
    registry_rows_called: AtomicUsize,
}

impl FakeProbe {
    fn new(os: OsKind) -> Self {
        Self {
            os,
            arch: "x86_64".to_string(),
            ram_bytes: Some((48 * (GIB as u64), 30 * (GIB as u64))),
            cpu_name: "Test CPU".to_string(),
            cpu_cores: 8,
            which_map: HashMap::new(),
            files: HashSet::new(),
            env_map: HashMap::new(),
            cmd_output: CommandOutput::not_found(),
            linux_gpus_override: Some(Vec::new()),
            registry_rows_data: Vec::new(),
            metal_working_set: None,
            calls: Mutex::new(Vec::new()),
            linux_gpus_called: AtomicUsize::new(0),
            registry_rows_called: AtomicUsize::new(0),
        }
    }

    fn recorded_calls(&self) -> Vec<(Vec<String>, Duration)> {
        self.calls.lock().unwrap().clone()
    }
}

impl SystemProbe for FakeProbe {
    fn os(&self) -> OsKind {
        self.os
    }

    fn arch(&self) -> String {
        self.arch.clone()
    }

    fn ram_bytes(&self) -> Option<(u64, u64)> {
        self.ram_bytes
    }

    fn cpu_name(&self) -> String {
        self.cpu_name.clone()
    }

    fn cpu_cores(&self) -> usize {
        self.cpu_cores
    }

    fn which(&self, name: &str) -> Option<String> {
        self.which_map.get(name).cloned()
    }

    fn is_file(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    fn env_var(&self, key: &str) -> Option<String> {
        self.env_map.get(key).cloned()
    }

    fn run_command(&self, argv: &[&str], timeout: Duration) -> CommandOutput {
        self.calls.lock().unwrap().push((
            argv.iter().map(|s| (*s).to_string()).collect(),
            timeout,
        ));
        self.cmd_output.clone()
    }

    fn linux_gpus(&self) -> Vec<GpuInfo> {
        self.linux_gpus_called.fetch_add(1, Ordering::Relaxed);
        self.linux_gpus_override.clone().unwrap_or_default()
    }

    fn registry_rows(&self) -> Vec<RegistryRow> {
        self.registry_rows_called.fetch_add(1, Ordering::Relaxed);
        self.registry_rows_data.clone()
    }

    fn metal_working_set_bytes(&self) -> Option<u64> {
        self.metal_working_set
    }
}

// 1. Reference: test_linux_gpus_reads_vendor_name_and_amd_memory
#[test]
fn test_linux_gpus_reads_vendor_name_and_amd_memory() {
    let tmp = TempDir::new("linux-gpus");
    write_card(tmp.path(), "card0", Some("8086:A780"), Some("i915"), None, None);
    write_card(
        tmp.path(),
        "card1",
        Some("1002:7550"),
        Some("amdgpu"),
        Some(17_095_983_104),
        Some(1_288_490_189),
    );
    write_card(tmp.path(), "card2", Some("10DE:2B85"), None, None, None);

    let db = write_pci_db(tmp.path());
    let rows = linux_gpus(&tmp.path().join("drm"), &db);
    let vendors: Vec<GpuVendor> = rows.iter().map(|r| r.vendor).collect();
    assert_eq!(vendors, vec![GpuVendor::Intel, GpuVendor::Amd, GpuVendor::Nvidia]);

    assert_eq!(
        rows[1],
        GpuInfo {
            vendor: GpuVendor::Amd,
            name: "AMD Radeon RX 9070/9070 XT/9070 GRE".to_string(),
            memory_gib: Some(15.92),
            free_gib: Some(14.72),
            source: GpuSource::Sysfs,
            pci_id: Some("1002:7550".to_string()),
            driver: Some("amdgpu".to_string()),
            shared_memory: false,
        }
    );
    assert_eq!(rows[0].name, "Intel UHD Graphics 770");
    assert_eq!(rows[0].driver.as_deref(), Some("i915"));
    assert_eq!(rows[2].name, "NVIDIA GeForce RTX 5090");
    assert_eq!(rows[2].driver, None);
    for row in [&rows[0], &rows[2]] {
        assert_eq!(row.memory_gib, None);
        assert_eq!(row.free_gib, None);
        assert_eq!(row.source, GpuSource::Sysfs);
        assert!(!row.shared_memory);
    }
}

// 2. Reference: test_linux_gpus_skips_connectors_and_other_vendors
#[test]
fn test_linux_gpus_skips_connectors_and_other_vendors() {
    let tmp = TempDir::new("linux-skip");
    write_card(tmp.path(), "card0", Some("1AF4:1050"), Some("virtio_gpu"), None, None);
    write_card(tmp.path(), "card1", Some("10DE:2B85"), Some("nvidia"), None, None);
    write_card(
        tmp.path(),
        "card1-DP-1",
        Some("1002:7550"),
        Some("amdgpu"),
        Some(17_095_983_104),
        Some(0),
    );
    write_card(tmp.path(), "card2", None, None, None, None);
    write_card(tmp.path(), "card3", Some("1002:75"), Some("amdgpu"), None, None);

    let db = write_pci_db(tmp.path());
    let rows = linux_gpus(&tmp.path().join("drm"), &db);
    let ids: Vec<Option<&str>> = rows.iter().map(|r| r.pci_id.as_deref()).collect();
    assert_eq!(ids, vec![Some("10de:2b85")]);
    assert!(linux_gpus(&tmp.path().join("absent"), &db).is_empty());
}

// 3. Reference: test_pci_name_without_database
#[test]
fn test_pci_name_without_database() {
    let tmp = TempDir::new("pci-missing");
    write_card(
        tmp.path(),
        "card0",
        Some("1002:7550"),
        Some("amdgpu"),
        Some(17_095_983_104),
        None,
    );
    let missing = vec![tmp.path().join("no-pci.ids")];
    let rows = linux_gpus(&tmp.path().join("drm"), &missing);
    assert_eq!(rows[0].name, "AMD GPU (1002:7550)");
    assert_eq!(rows[0].memory_gib, Some(15.92));
    assert_eq!(rows[0].free_gib, None);

    let files = write_pci_db(tmp.path());
    assert_eq!(pci_name("10de:2c02", &files), "GB203GL");
    assert_eq!(pci_name("10de:ffff", &files), "");

    let mut combined = missing;
    combined.extend(files);
    assert!(pci_name("1002:7550", &combined).starts_with("Radeon"));
}

// 4. Reference: test_nvidia_smi_parses_every_gpu
#[test]
fn test_nvidia_smi_parses_every_gpu() {
    let rows = nvidia_smi_gpus(
        "NVIDIA GeForce RTX 5090, 32607, 31000\n\
         GeForce RTX 4090, 24564, [N/A]\n\
         \n\
         Quadro, Special Edition, [Not Supported], 8000\n",
    );
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "NVIDIA GeForce RTX 5090",
            "NVIDIA GeForce RTX 4090",
            "NVIDIA Quadro, Special Edition",
        ]
    );
    let mems: Vec<Option<f64>> = rows.iter().map(|r| r.memory_gib).collect();
    let frees: Vec<Option<f64>> = rows.iter().map(|r| r.free_gib).collect();
    assert_eq!(mems, vec![Some(31.84), Some(23.99), None]);
    assert_eq!(frees, vec![Some(30.27), None, Some(7.81)]);
    for row in &rows {
        assert_eq!(row.vendor, GpuVendor::Nvidia);
        assert_eq!(row.source, GpuSource::NvidiaSmi);
        assert_eq!(row.driver.as_deref(), Some("nvidia"));
        assert_eq!(row.pci_id, None);
        assert!(!row.shared_memory);
    }
    assert!(nvidia_smi_gpus("").is_empty());
    assert!(nvidia_smi_gpus("NVIDIA-SMI has failed\n").is_empty());
}

// 5. Reference: test_nvidia_smi_spawns_nothing_without_executable
#[test]
fn test_nvidia_smi_spawns_nothing_without_executable() {
    let tmp = TempDir::new("no-smi");

    let mut linux = FakeProbe::new(OsKind::Linux);
    linux
        .env_map
        .insert("ProgramFiles".to_string(), tmp.path().to_string_lossy().into_owned());
    assert_eq!(query_nvidia_smi(&linux), "");
    assert!(linux.recorded_calls().is_empty());

    let mut win = FakeProbe::new(OsKind::Windows);
    win.env_map
        .insert("ProgramFiles".to_string(), tmp.path().to_string_lossy().into_owned());
    assert_eq!(query_nvidia_smi(&win), "");
    assert!(win.recorded_calls().is_empty());

    // Even if WSL path is marked as a file, Windows never uses the WSL path.
    win.files.insert(PathBuf::from(WSL_NVIDIA_SMI));
    assert_eq!(query_nvidia_smi(&win), "");
    assert!(win.recorded_calls().is_empty());
}

// 6. Reference: test_nvidia_smi_query_is_quiet_and_bounded
#[test]
fn test_nvidia_smi_query_is_quiet_and_bounded() {
    let tmp = TempDir::new("smi-bounded");
    let exe = tmp.path().join("nvidia-smi");
    fs::write(&exe, "").expect("write stub");
    let exe_str = exe.to_string_lossy().into_owned();

    let mut probe = FakeProbe::new(OsKind::Linux);
    probe.which_map.insert("nvidia-smi".to_string(), exe_str.clone());
    probe.files.insert(exe.clone());
    probe.cmd_output = CommandOutput::ok("A, 1, 1\n");

    assert_eq!(query_nvidia_smi(&probe), "A, 1, 1\n");
    let calls = probe.recorded_calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].0,
        vec![
            exe_str,
            NVIDIA_SMI_ARGS[0].to_string(),
            NVIDIA_SMI_ARGS[1].to_string(),
        ]
    );
    assert_eq!(calls[0].1, NVIDIA_SMI_TIMEOUT);

    // Non-zero exit, timeout, or missing returns empty string.
    for failure in [
        CommandOutput::not_found(),
        CommandOutput::failed(None),
        CommandOutput::failed(Some(9)),
    ] {
        probe.cmd_output = failure;
        assert_eq!(query_nvidia_smi(&probe), "");
    }
}

// 7. Reference: test_nvidia_smi_windows_fallback_path
#[test]
fn test_nvidia_smi_windows_fallback_path() {
    let tmp = TempDir::new("smi-win-fallback");
    let exe = tmp
        .path()
        .join("NVIDIA Corporation")
        .join("NVSMI")
        .join("nvidia-smi.exe");
    fs::create_dir_all(exe.parent().unwrap()).expect("mkdir");
    fs::write(&exe, "").expect("write stub");

    let mut win = FakeProbe::new(OsKind::Windows);
    win.env_map
        .insert("ProgramFiles".to_string(), tmp.path().to_string_lossy().into_owned());
    win.files.insert(exe.clone());
    win.cmd_output = CommandOutput::ok("");
    query_nvidia_smi(&win);
    assert_eq!(win.recorded_calls()[0].0[0], exe.to_string_lossy());

    let mut linux_none = FakeProbe::new(OsKind::Linux);
    linux_none
        .env_map
        .insert("ProgramFiles".to_string(), tmp.path().to_string_lossy().into_owned());
    assert_eq!(query_nvidia_smi(&linux_none), "");
    assert!(linux_none.recorded_calls().is_empty());

    let mut linux_wsl = FakeProbe::new(OsKind::Linux);
    linux_wsl.files.insert(PathBuf::from(WSL_NVIDIA_SMI));
    linux_wsl.cmd_output = CommandOutput::ok("");
    query_nvidia_smi(&linux_wsl);
    assert_eq!(linux_wsl.recorded_calls()[0].0[0], WSL_NVIDIA_SMI);
}

// 8. Reference: test_registry_gpus_reads_qword_and_binary
#[test]
fn test_registry_gpus_reads_qword_and_binary() {
    let rows = registry_gpus(&[
        reg_row(&[
            ("DriverDesc", RegistryValue::String("NVIDIA GeForce RTX 5090".into())),
            (
                "MatchingDeviceId",
                RegistryValue::String(r"PCI\VEN_10DE&DEV_2B85&SUBSYS_89E01043".into()),
            ),
            ("HardwareInformation.qwMemorySize", RegistryValue::Integer(34_190_917_632)),
            ("HardwareInformation.MemorySize", RegistryValue::Integer(4_293_918_720)),
        ]),
        reg_row(&[
            ("DriverDesc", RegistryValue::String(" AMD Radeon RX 9070 XT ".into())),
            (
                "MatchingDeviceId",
                RegistryValue::String(r"pci\ven_1002&dev_7550&rev_c0".into()),
            ),
            (
                "HardwareInformation.qwMemorySize",
                RegistryValue::Bytes(17_095_983_104u64.to_le_bytes().to_vec()),
            ),
        ]),
    ]);

    assert_eq!(
        rows.iter().map(|r| r.memory_gib).collect::<Vec<_>>(),
        vec![Some(31.84), Some(15.92)]
    );
    assert_eq!(
        rows.iter().map(|r| r.pci_id.as_deref()).collect::<Vec<_>>(),
        vec![Some("10de:2b85"), Some("1002:7550")]
    );
    assert_eq!(rows[1].name, "AMD Radeon RX 9070 XT");
    for row in &rows {
        assert_eq!(row.source, GpuSource::Registry);
        assert_eq!(row.free_gib, None);
        assert_eq!(row.driver, None);
    }
}

// 9. Reference: test_registry_gpus_filters
#[test]
fn test_registry_gpus_filters() {
    let rows = registry_gpus(&[
        reg_row(&[
            (
                "DriverDesc",
                RegistryValue::String("Microsoft Basic Display Adapter".into()),
            ),
            ("MatchingDeviceId", RegistryValue::String(r"PCI\CC_0300".into())),
        ]),
        reg_row(&[
            ("DriverDesc", RegistryValue::String("Remote Display Adapter".into())),
            (
                "MatchingDeviceId",
                RegistryValue::String(r"root\rdpidd_indirectdisplay".into()),
            ),
        ]),
        reg_row(&[(
            "MatchingDeviceId",
            RegistryValue::String(r"PCI\VEN_10DE&DEV_2B85".into()),
        )]),
        reg_row(&[
            ("DriverDesc", RegistryValue::String("Intel(R) UHD Graphics 770".into())),
            ("MatchingDeviceId", RegistryValue::String(r"PCI\VEN_8086&DEV_A780".into())),
            ("HardwareInformation.MemorySize", RegistryValue::Integer(4_293_918_720)),
        ]),
        reg_row(&[
            ("DriverDesc", RegistryValue::String("Intel(R) UHD Graphics 770".into())),
            ("MatchingDeviceId", RegistryValue::String(r"PCI\VEN_8086&DEV_A780".into())),
            ("HardwareInformation.MemorySize", RegistryValue::Integer(4_293_918_720)),
        ]),
        reg_row(&[
            ("DriverDesc", RegistryValue::String("Intel(R) Arc(TM) Graphics".into())),
            ("MatchingDeviceId", RegistryValue::String(r"PCI\VEN_8086&DEV_7D55".into())),
            ("HardwareInformation.qwMemorySize", RegistryValue::String("unexpected".into())),
            (
                "HardwareInformation.MemorySize",
                RegistryValue::Bytes(134_217_728u32.to_le_bytes().to_vec()),
            ),
        ]),
        reg_row(&[
            ("DriverDesc", RegistryValue::String("AMD Radeon(TM) Graphics".into())),
            ("MatchingDeviceId", RegistryValue::String(r"PCI\VEN_1002&DEV_15BF".into())),
            ("HardwareInformation.qwMemorySize", RegistryValue::Integer(0)),
        ]),
    ]);

    let summary: Vec<(&str, Option<f64>)> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.memory_gib))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Intel(R) UHD Graphics 770", None),
            ("Intel(R) Arc(TM) Graphics", Some(0.12)),
            ("AMD Radeon(TM) Graphics", None),
        ]
    );
}

// 10. Reference: test_registry_rows_reads_driver_keys (via reg.exe query output)
#[test]
fn test_registry_rows_reads_driver_keys() {
    let reg_output = format!(
        concat!(
            "\n",
            "HKEY_LOCAL_MACHINE\\{cls}\\0000\n",
            "    DriverDesc    REG_SZ    AMD Radeon RX 9070 XT\n",
            "    MatchingDeviceId    REG_SZ    PCI\\VEN_1002&DEV_7550\n",
            "    HardwareInformation.qwMemorySize    REG_QWORD    0x3fb000000\n",
            "    ProviderName    REG_SZ    Advanced Micro Devices, Inc.\n",
            "\n",
            "HKEY_LOCAL_MACHINE\\{cls}\\0000\\Settings\n",
            "    DriverDesc    REG_SZ    nested should be ignored\n",
            "\n",
            "HKEY_LOCAL_MACHINE\\{cls}\\Properties\n",
            "\n",
            "HKEY_LOCAL_MACHINE\\{cls}\\Configuration\n",
            "    DriverDesc    REG_SZ    not a driver key\n",
            "\n",
            "HKEY_LOCAL_MACHINE\\{cls}\\0002\n",
            "    DriverDesc    REG_SZ    Intel(R) UHD Graphics 770\n",
        ),
        cls = DISPLAY_CLASS,
    );

    let rows = parse_reg_query_display_class(&reg_output);
    assert_eq!(
        rows,
        vec![
            reg_row(&[
                ("DriverDesc", RegistryValue::String("AMD Radeon RX 9070 XT".into())),
                (
                    "MatchingDeviceId",
                    RegistryValue::String(r"PCI\VEN_1002&DEV_7550".into()),
                ),
                (
                    "HardwareInformation.qwMemorySize",
                    RegistryValue::Integer(17_095_983_104),
                ),
            ]),
            reg_row(&[(
                "DriverDesc",
                RegistryValue::String("Intel(R) UHD Graphics 770".into()),
            )]),
        ]
    );
    assert_eq!(registry_gpus(&rows)[0].memory_gib, Some(15.92));
    assert!(parse_reg_query_display_class("").is_empty());
}

// 11. Reference: test_merge_and_primary
#[test]
fn test_merge_and_primary() {
    let smi = vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA RTX 4060",
        Some(8.0),
        Some(7.0),
        GpuSource::NvidiaSmi,
    )];
    let stale = gpu(
        GpuVendor::Nvidia,
        "NVIDIA RTX 4060",
        Some(8.0),
        None,
        GpuSource::Registry,
    );
    let radeon = gpu(
        GpuVendor::Amd,
        "AMD Radeon RX 9070 XT",
        Some(15.92),
        None,
        GpuSource::Registry,
    );
    let merged = merge_gpus(vec![stale.clone(), radeon.clone()], smi.clone());
    assert_eq!(merged, vec![smi[0].clone(), radeon.clone()]);
    assert_eq!(
        merge_gpus(vec![stale.clone(), radeon.clone()], vec![]),
        vec![stale.clone(), radeon.clone()]
    );
    assert_eq!(primary_gpu(&merged), Some(0));

    let small = gpu(
        GpuVendor::Intel,
        "Intel UHD",
        Some(0.12),
        None,
        GpuSource::Registry,
    );
    assert_eq!(primary_gpu(&[small, radeon, stale]), Some(1));

    let mut unread = vec![
        gpu(GpuVendor::Intel, "intel", None, None, GpuSource::Sysfs),
        gpu(GpuVendor::Amd, "amd", None, None, GpuSource::Sysfs),
    ];
    assert_eq!(primary_gpu(&unread), Some(1));
    unread.push(gpu(GpuVendor::Nvidia, "nvidia", None, None, GpuSource::Sysfs));
    assert_eq!(primary_gpu(&unread), Some(2));

    let twin = gpu(
        GpuVendor::Nvidia,
        "NVIDIA RTX 4090",
        Some(23.99),
        Some(20.0),
        GpuSource::NvidiaSmi,
    );
    assert_eq!(primary_gpu(&[twin.clone(), twin]), Some(0));
    assert_eq!(primary_gpu(&[]), None);
}

// 12. Reference: test_summarise_cases
#[test]
fn test_summarise_cases() {
    let chip = gpu(
        GpuVendor::Apple,
        "Apple M3 Max",
        Some(48.0),
        Some(30.24),
        GpuSource::Metal,
    );
    let mac = summarise(
        OsKind::Macos,
        "arm64",
        "Apple M3 Max",
        16,
        48.0,
        30.24,
        vec![chip.clone()],
        true,
        Some(37.44),
        Some(WorkingSetSource::Metal),
    );
    assert_eq!(mac.schema, 1);
    assert_eq!(mac.os, OsKind::Macos);
    assert_eq!(mac.arch, "arm64");
    assert_eq!(mac.cpu, "Apple M3 Max");
    assert_eq!(mac.cpu_cores, 16);
    assert_eq!(mac.ram_gib, 48.0);
    assert_eq!(mac.ram_free_gib, 30.24);
    assert!(mac.unified);
    assert_eq!(mac.primary, Some(0));
    assert_eq!(mac.gpu_vendor, GpuVendor::Apple);
    assert_eq!(mac.backend, Backend::Metal);
    assert_eq!(mac.memory_kind, MemoryKind::Unified);
    assert_eq!(mac.memory_gib, Some(48.0));
    assert_eq!(mac.free_gib, Some(30.24));
    assert_eq!(mac.working_set_gib, Some(37.44));
    assert_eq!(mac.working_set_source, Some(WorkingSetSource::Metal));
    assert_eq!(mac.label, "Apple M3 Max · 48 GiB unified memory");
    assert!(mac.unknown.is_empty());
    assert!(mac.notes.is_empty());
    assert!(mac.gpus[0].shared_memory);

    let guessed = summarise(
        OsKind::Macos,
        "arm64",
        "",
        8,
        16.0,
        8.0,
        vec![chip],
        true,
        Some(10.56),
        Some(WorkingSetSource::Estimate),
    );
    assert_eq!(guessed.label, "Apple Silicon · 16 GiB unified memory");
    assert_eq!(guessed.unknown.len(), 1);
    assert!(guessed.unknown[0].contains("Metal did not report its memory limit"));

    let bare = computer(vec![]);
    assert_eq!(bare.gpu_vendor, GpuVendor::None);
    assert_eq!(bare.backend, Backend::Cpu);
    assert_eq!(bare.memory_kind, MemoryKind::Ram);
    assert_eq!(bare.memory_gib, Some(64.0));
    assert_eq!(bare.free_gib, Some(40.0));
    assert_eq!(bare.primary, None);
    assert_eq!(bare.label, "No supported GPU found · 64 GiB memory");
    assert!(bare.unknown.is_empty());
    assert!(bare.notes.is_empty());

    for (vendor, backend, words) in [
        (GpuVendor::Nvidia, Backend::Cuda, "nvidia-smi did not answer"),
        (GpuVendor::Amd, Backend::Vulkan, "AMD GPU's memory from its driver"),
        (GpuVendor::Intel, Backend::Vulkan, "cannot read Intel GPU memory"),
    ] {
        let unread = computer(vec![gpu(vendor, "Some GPU", None, Some(3.0), GpuSource::Sysfs)]);
        assert_eq!(unread.gpu_vendor, vendor);
        assert_eq!(unread.backend, backend);
        assert_eq!(unread.memory_kind, MemoryKind::Vram);
        assert_eq!(unread.memory_gib, None);
        assert_eq!(unread.free_gib, None);
        assert_eq!(unread.label, "Some GPU · memory unknown");
        assert_eq!(unread.unknown.len(), 1);
        assert!(unread.unknown[0].contains(words));
    }

    let tiny = computer(vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA GeForce GT 1030",
        Some(2.0),
        Some(1.5),
        GpuSource::NvidiaSmi,
    )]);
    assert_eq!(tiny.gpu_vendor, GpuVendor::Nvidia);
    assert_eq!(tiny.backend, Backend::Cpu);
    assert_eq!(tiny.memory_kind, MemoryKind::Ram);
    assert_eq!(tiny.memory_gib, Some(64.0));
    assert_eq!(tiny.free_gib, Some(40.0));
    assert_eq!(tiny.primary, Some(0));
    assert_eq!(
        tiny.label,
        "NVIDIA GeForce GT 1030 · 2.0 GiB (too small for local models)"
    );
    assert_eq!(tiny.notes.len(), 1);
    assert!(tiny.notes[0].contains("models run on the processor"));
    assert!(tiny.unknown.is_empty());

    let normal = computer(vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA GeForce RTX 4090",
        Some(23.99),
        Some(20.0),
        GpuSource::NvidiaSmi,
    )]);
    assert_eq!(normal.gpu_vendor, GpuVendor::Nvidia);
    assert_eq!(normal.backend, Backend::Cuda);
    assert_eq!(normal.memory_kind, MemoryKind::Vram);
    assert_eq!(normal.memory_gib, Some(23.99));
    assert_eq!(normal.free_gib, Some(20.0));
    assert_eq!(normal.label, "NVIDIA GeForce RTX 4090 · 24.0 GiB");
    assert!(normal.unknown.is_empty());
    assert!(normal.notes.is_empty());
    assert_eq!(normal.working_set_gib, None);
    assert_eq!(normal.working_set_source, None);

    let listed = computer(vec![
        gpu(
            GpuVendor::Amd,
            "AMD Radeon RX 9070 XT",
            Some(15.92),
            None,
            GpuSource::Registry,
        ),
        gpu(
            GpuVendor::Intel,
            "Intel(R) UHD Graphics 770",
            Some(0.12),
            None,
            GpuSource::Registry,
        ),
    ]);
    assert_eq!(listed.primary, Some(0));
    assert_eq!(listed.backend, Backend::Vulkan);
    assert_eq!(listed.label, "AMD Radeon RX 9070 XT · 15.9 GiB");
    assert_eq!(
        listed.unknown,
        vec![
            "Eva cannot read how much GPU memory is in use on this system.",
            "GPU details come from the Windows driver registry, which can still list a card that was removed.",
        ]
    );
    assert!(listed.notes.is_empty());

    let pair = computer(vec![
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 4090",
            Some(23.99),
            Some(20.0),
            GpuSource::NvidiaSmi,
        ),
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 5090",
            Some(31.84),
            Some(30.0),
            GpuSource::NvidiaSmi,
        ),
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce GT 1030",
            Some(2.0),
            Some(1.0),
            GpuSource::NvidiaSmi,
        ),
    ]);
    assert_eq!(pair.primary, Some(1));
    assert_eq!(pair.memory_gib, Some(31.84));
    assert_eq!(
        pair.notes,
        vec!["2 NVIDIA GPUs were found; model picks are sized for the largest one."]
    );
}

// 13. Reference: test_hardware_tuple
#[test]
fn test_hardware_tuple() {
    let twins = computer(vec![
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 4090",
            Some(23.99),
            Some(20.0),
            GpuSource::NvidiaSmi,
        ),
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 4090",
            Some(23.99),
            Some(10.5),
            GpuSource::NvidiaSmi,
        ),
    ]);
    assert_eq!(
        hardware_legacy(&twins),
        HardwareSummary {
            name: "2× NVIDIA GeForce RTX 4090".to_string(),
            total_gib: 47.98,
            free_gib: 30.5,
            ram_gib: 64.0,
        }
    );

    let mixed = computer(vec![
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 5090",
            Some(31.84),
            None,
            GpuSource::NvidiaSmi,
        ),
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce RTX 4090",
            Some(23.99),
            Some(20.0),
            GpuSource::NvidiaSmi,
        ),
        gpu(
            GpuVendor::Nvidia,
            "NVIDIA GeForce GT 1030",
            Some(2.0),
            Some(1.0),
            GpuSource::NvidiaSmi,
        ),
        gpu(
            GpuVendor::Amd,
            "AMD Radeon RX 9070 XT",
            Some(15.92),
            Some(15.0),
            GpuSource::Sysfs,
        ),
    ]);
    assert_eq!(
        hardware_legacy(&mixed),
        HardwareSummary {
            name: "NVIDIA GeForce RTX 5090 + NVIDIA GeForce RTX 4090".to_string(),
            total_gib: 55.83,
            free_gib: 51.84,
            ram_gib: 64.0,
        }
    );

    let single = computer(vec![gpu(
        GpuVendor::Amd,
        "AMD Radeon RX 9070 XT",
        Some(15.92),
        None,
        GpuSource::Registry,
    )]);
    assert_eq!(
        hardware_legacy(&single),
        HardwareSummary {
            name: "AMD Radeon RX 9070 XT".to_string(),
            total_gib: 15.92,
            free_gib: 15.92,
            ram_gib: 64.0,
        }
    );

    let unread = computer(vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA GPU (10de:2b85)",
        None,
        None,
        GpuSource::Sysfs,
    )]);
    assert_eq!(
        hardware_legacy(&unread),
        HardwareSummary {
            name: "NVIDIA GPU (10de:2b85) · memory unknown".to_string(),
            total_gib: 0.0,
            free_gib: 0.0,
            ram_gib: 64.0,
        }
    );

    assert_eq!(
        hardware_legacy(&computer(vec![])),
        HardwareSummary {
            name: "No supported GPU found · 64 GiB memory".to_string(),
            total_gib: 0.0,
            free_gib: 0.0,
            ram_gib: 64.0,
        }
    );

    let chip = gpu(
        GpuVendor::Apple,
        "Apple M3 Max",
        Some(48.0),
        Some(30.24),
        GpuSource::Metal,
    );
    let mut mac = summarise(
        OsKind::Macos,
        "arm64",
        "Apple M3 Max",
        16,
        48.0,
        30.24,
        vec![chip],
        true,
        Some(37.44),
        Some(WorkingSetSource::Metal),
    );
    assert_eq!(
        hardware_legacy(&mac),
        HardwareSummary {
            name: "Apple M3 Max".to_string(),
            total_gib: 48.0,
            free_gib: 30.24,
            ram_gib: 48.0,
        }
    );
    mac.cpu.clear();
    assert_eq!(hardware_legacy(&mac).name, "Apple Silicon");
}

// 14. Reference: test_hardware_info_never_raises_and_caches
#[test]
fn test_hardware_info_never_raises_and_caches() {
    let broken_cache = HardwareCache::new();
    let info = broken_cache.get_or_detect(false, || -> HardwareInfo {
        panic!("broken");
    });
    assert_eq!(info.backend, Backend::Cpu);
    assert_eq!(info.os, OsKind::Other);
    assert_eq!(
        info.unknown,
        vec!["Eva could not inspect this computer's hardware."]
    );

    let found = computer(vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA GeForce RTX 4090",
        Some(23.99),
        Some(20.0),
        GpuSource::NvidiaSmi,
    )]);
    let cache = HardwareCache::new();
    let calls = AtomicUsize::new(0);
    let mut first = cache.get_or_detect(false, || {
        calls.fetch_add(1, Ordering::Relaxed);
        found.clone()
    });
    first.label = "changed".to_string();
    first.gpus.clear();
    first.notes.push("changed".to_string());

    let second = cache.get_or_detect(false, || {
        calls.fetch_add(1, Ordering::Relaxed);
        found.clone()
    });
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(second, found);

    let _third = cache.get_or_detect(true, || {
        calls.fetch_add(1, Ordering::Relaxed);
        found.clone()
    });
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

// 15. Reference: test_detect_linux_merges_sysfs_and_nvidia_smi
#[test]
fn test_detect_linux_merges_sysfs_and_nvidia_smi() {
    let radeon = gpu(
        GpuVendor::Amd,
        "AMD Radeon RX 9070 XT",
        Some(15.92),
        Some(14.72),
        GpuSource::Sysfs,
    );
    let nouveau = gpu(
        GpuVendor::Nvidia,
        "NVIDIA GPU (10de:2b85)",
        None,
        None,
        GpuSource::Sysfs,
    );

    let mut probe = FakeProbe::new(OsKind::Linux);
    probe.linux_gpus_override = Some(vec![radeon, nouveau]);
    probe
        .which_map
        .insert("nvidia-smi".to_string(), "/usr/bin/nvidia-smi".to_string());
    probe.files.insert(PathBuf::from("/usr/bin/nvidia-smi"));
    probe.cmd_output = CommandOutput::ok("GeForce RTX 5090, 32607, 31000\n");

    let info = detect_with(&probe);
    assert_eq!(probe.registry_rows_called.load(Ordering::Relaxed), 0);
    assert_eq!(info.os, OsKind::Linux);
    assert_eq!(info.arch, "x86_64");
    assert_eq!(info.cpu, "Test CPU");
    assert_eq!(info.cpu_cores, 8);
    assert_eq!(info.ram_gib, 48.0);
    assert_eq!(info.ram_free_gib, 30.0);
    assert_eq!(
        info.gpus
            .iter()
            .map(|g| (g.vendor, g.source))
            .collect::<Vec<_>>(),
        vec![
            (GpuVendor::Nvidia, GpuSource::NvidiaSmi),
            (GpuVendor::Amd, GpuSource::Sysfs),
        ]
    );
    assert_eq!(info.gpu_vendor, GpuVendor::Nvidia);
    assert_eq!(info.backend, Backend::Cuda);
    assert_eq!(info.memory_gib, Some(31.84));
    assert!(!info.unified);
}

// 16. Reference: test_detect_windows_reads_registry
#[test]
fn test_detect_windows_reads_registry() {
    let mut probe = FakeProbe::new(OsKind::Windows);
    probe.arch = "AMD64".to_string();
    probe.registry_rows_data = vec![reg_row(&[
        ("DriverDesc", RegistryValue::String("AMD Radeon RX 9070 XT".into())),
        (
            "MatchingDeviceId",
            RegistryValue::String(r"PCI\VEN_1002&DEV_7550".into()),
        ),
        (
            "HardwareInformation.qwMemorySize",
            RegistryValue::Integer(17_095_983_104),
        ),
    ])];

    let info = detect_with(&probe);
    assert_eq!(probe.linux_gpus_called.load(Ordering::Relaxed), 0);
    assert_eq!(info.os, OsKind::Windows);
    assert_eq!(info.arch, "x86_64");
    assert_eq!(info.gpu_vendor, GpuVendor::Amd);
    assert_eq!(info.backend, Backend::Vulkan);
    assert_eq!(info.memory_gib, Some(15.92));
    assert_eq!(info.free_gib, None);
    assert_eq!(info.unknown.len(), 2);
}

// 17. Reference: test_detect_apple_reads_metal_or_estimates
#[test]
fn test_detect_apple_reads_metal_or_estimates() {
    let mut probe = FakeProbe::new(OsKind::Macos);
    probe.arch = "arm64".to_string();
    probe.metal_working_set = Some(40_200_896_512);

    let info = detect_with(&probe);
    assert_eq!(info.os, OsKind::Macos);
    assert_eq!(info.arch, "arm64");
    assert_eq!(info.gpu_vendor, GpuVendor::Apple);
    assert_eq!(info.backend, Backend::Metal);
    assert_eq!(info.working_set_gib, Some(37.44));
    assert_eq!(info.working_set_source, Some(WorkingSetSource::Metal));
    assert_eq!(
        info.gpus,
        vec![GpuInfo {
            vendor: GpuVendor::Apple,
            name: "Test CPU".to_string(),
            memory_gib: Some(48.0),
            free_gib: Some(30.0),
            source: GpuSource::Metal,
            pci_id: None,
            driver: None,
            shared_memory: true,
        }]
    );
    assert!(info.unknown.is_empty());

    probe.metal_working_set = Some(0);
    let guessed = detect_with(&probe);
    assert_eq!(guessed.working_set_gib, Some(36.0));
    assert_eq!(guessed.working_set_source, Some(WorkingSetSource::Estimate));
    assert_eq!(guessed.unknown.len(), 1);
    assert_eq!(probe.linux_gpus_called.load(Ordering::Relaxed), 0);
    assert!(probe.recorded_calls().is_empty());
}

// 18. Reference: test_detect_other_systems_probe_only_nvidia_smi
#[test]
fn test_detect_other_systems_probe_only_nvidia_smi() {
    let intel_mac = FakeProbe::new(OsKind::Macos);
    let info = detect_with(&intel_mac);
    assert_eq!(info.os, OsKind::Macos);
    assert_eq!(info.gpu_vendor, GpuVendor::None);
    assert_eq!(info.backend, Backend::Cpu);
    assert_eq!(info.memory_kind, MemoryKind::Ram);
    assert_eq!(intel_mac.linux_gpus_called.load(Ordering::Relaxed), 0);
    assert_eq!(intel_mac.registry_rows_called.load(Ordering::Relaxed), 0);

    let freebsd = FakeProbe::new(OsKind::Other);
    assert_eq!(detect_with(&freebsd).os, OsKind::Other);

    let mut arm_linux = FakeProbe::new(OsKind::Linux);
    arm_linux.arch = "aarch64".to_string();
    assert_eq!(detect_with(&arm_linux).arch, "arm64");
}

// 19. Reference: test_cpu_name_platform_branches
#[test]
fn test_cpu_name_platform_branches() {
    let cpuinfo = "processor\t: 0\nmodel name\t: AMD Ryzen 7 9800X3D 8-Core Processor\n";
    assert_eq!(parse_proc_cpuinfo(cpuinfo), "AMD Ryzen 7 9800X3D 8-Core Processor");
    assert_eq!(parse_proc_cpuinfo(""), "");

    let reg_cpu = concat!(
        "\n",
        "HKEY_LOCAL_MACHINE\\HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0\n",
        "    ProcessorNameString    REG_SZ    Intel(R) Core(TM) i9  \n",
    );
    assert_eq!(parse_reg_query_cpu_name(reg_cpu), "Intel(R) Core(TM) i9");
    assert_eq!(parse_reg_query_cpu_name(""), "");
}

// 20. Model memory fit classification (all branches + boundary)
#[test]
fn test_fit_verdicts() {
    let gib = GIB as u64;

    // Unified memory
    assert_eq!(
        fit(32 * gib, 0.0, 48.0, true),
        FitVerdict::UnifiedMemoryCandidate
    );
    assert_eq!(
        fit(39 * gib, 0.0, 48.0, true),
        FitVerdict::ExceedsMemoryEstimate
    );

    // Unknown / zero VRAM
    assert_eq!(fit(4 * gib, 0.0, 64.0, false), FitVerdict::GpuUnknown);

    // Fits in VRAM (<= 80%)
    assert_eq!(fit(16 * gib, 24.0, 64.0, false), FitVerdict::GpuCandidate);

    // Fits with offload (<= 80% of RAM + VRAM)
    assert_eq!(fit(30 * gib, 24.0, 64.0, false), FitVerdict::OffloadCandidate);

    // Exceeds RAM + VRAM estimate
    assert_eq!(fit(80 * gib, 24.0, 64.0, false), FitVerdict::ExceedsEstimate);

    // HardwareInfo::fit convenience method
    let discrete = computer(vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA GeForce RTX 4090",
        Some(24.0),
        Some(20.0),
        GpuSource::NvidiaSmi,
    )]);
    assert_eq!(discrete.fit(18 * gib), FitVerdict::GpuCandidate);
    assert_eq!(discrete.fit(30 * gib), FitVerdict::OffloadCandidate);
    assert_eq!(discrete.fit(80 * gib), FitVerdict::ExceedsEstimate);

    let cpu_only = computer(vec![]);
    assert_eq!(cpu_only.fit(4 * gib), FitVerdict::GpuUnknown);
}

// 21. macOS sysctl wired limit parsing
#[test]
fn test_sysctl_wired_limit_parsing() {
    assert_eq!(
        parse_sysctl_wired_limit_mb("36864\n"),
        Some(36_864 * 1024 * 1024)
    );
    assert_eq!(parse_sysctl_wired_limit_mb("0\n"), None);
    assert_eq!(parse_sysctl_wired_limit_mb(""), None);
    assert_eq!(parse_sysctl_wired_limit_mb("not-a-number"), None);
}

// 22. Bounded command runner handles missing executables cleanly
#[test]
fn test_run_command_missing_executable_is_not_found() {
    let out = run_command(
        &["eva-hardware-nonexistent-binary-xyz-9999"],
        Duration::from_secs(1),
    );
    assert!(out.not_found);
    assert_eq!(out.status, None);
    assert!(out.stdout.is_empty());
}

// 23. JSON serialization round-trip & eva-recommend field compatibility
#[test]
fn test_hardware_info_json_roundtrip() {
    let info = computer(vec![gpu(
        GpuVendor::Nvidia,
        "NVIDIA GeForce RTX 4090",
        Some(23.99),
        Some(20.0),
        GpuSource::NvidiaSmi,
    )]);
    let json = serde_json::to_string(&info).expect("serialize HardwareInfo");
    let decoded: HardwareInfo = serde_json::from_str(&json).expect("deserialize HardwareInfo");
    assert_eq!(decoded, info);

    let value: serde_json::Value = serde_json::from_str(&json).expect("parse json value");
    assert_eq!(value["backend"], "cuda");
    assert_eq!(value["gpu_vendor"], "nvidia");
    assert_eq!(value["memory_kind"], "vram");
    assert_eq!(value["ram_gib"], 64.0);
    assert_eq!(value["memory_gib"], 23.99);
    assert_eq!(value["free_gib"], 20.0);
    assert_eq!(value["cpu_cores"], 8);
    assert_eq!(value["gpus"][0]["source"], "nvidia-smi");
    assert_eq!(value["gpus"][0]["shared_memory"], false);

    // FitVerdict serializes to the exact reference string.
    assert_eq!(
        serde_json::to_string(&FitVerdict::OffloadCandidate).unwrap(),
        "\"Offload candidate\""
    );
}

// 24. Real-host smoke check for hardware_info(true) and hardware()
#[test]
fn test_real_hardware_info_smoke() {
    let info = eva_hardware::hardware_info(true);
    assert_eq!(info.schema, 1);
    assert!(info.cpu_cores >= 1);
    assert!(info.ram_gib > 0.0);
    assert!(!info.label.is_empty());
    let summary = eva_hardware::hardware();
    assert!(!summary.name.is_empty());
    assert_eq!(summary.ram_gib, info.ram_gib);
    println!("{}", serde_json::to_string_pretty(&info).unwrap());
}

#[test]
fn test_user_facing_messages_name_eva_not_workbench() {
    let metal = summarise(
        OsKind::Macos,
        "arm64",
        "Apple M2",
        8,
        16.0,
        10.0,
        vec![gpu(
            GpuVendor::Apple,
            "Apple M2",
            Some(10.56),
            None,
            GpuSource::Metal,
        )],
        true,
        Some(10.56),
        Some(WorkingSetSource::Estimate),
    );
    assert_eq!(
        metal.unknown,
        vec![
            "Metal did not report its memory limit, so Eva estimated it from the installed memory."
        ]
    );
    assert!(metal.unknown.iter().all(|s| !s.contains("Workbench")));

    for (vendor, name) in [
        (GpuVendor::Nvidia, "NVIDIA GeForce RTX 4090"),
        (GpuVendor::Amd, "AMD Radeon RX 7900"),
        (GpuVendor::Intel, "Intel Arc A770"),
    ] {
        let info = computer(vec![gpu(vendor, name, None, None, GpuSource::Sysfs)]);
        assert!(!info.unknown.is_empty());
        for msg in &info.unknown {
            assert!(msg.contains("Eva"), "expected Eva in: {msg}");
            assert!(!msg.contains("Workbench"), "unexpected Workbench in: {msg}");
        }
    }
}

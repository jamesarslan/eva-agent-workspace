//! Golden tests comparing Rust `choose_backend` and `plan` against JSON fixtures
//! generated from the Python reference `setup_engines.py`.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eva_engines::{
    choose_backend, plan, AssetCatalog, CancelToken, CommandOutput, EngineError, EngineHost,
    HttpClient, HttpError, HttpStream, InstallPlan, System, Vendor,
};
use serde::Deserialize;
use tempfile::TempDir;

struct PanicHttp;
impl HttpClient for PanicHttp {
    fn get(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        panic!("network should not be called during golden tests");
    }
}

struct GoldenHost {
    system: System,
    arch: String,
    gpu: String,
    drm_root: PathBuf,
    rows: Vec<(String, String)>,
    vulkan: bool,
    rosetta: bool,
    has_git: bool,
    http: PanicHttp,
}

impl EngineHost for GoldenHost {
    fn system(&self) -> System {
        self.system
    }

    fn arch(&self) -> String {
        self.arch.clone()
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        match program {
            "nvidia-smi" if !self.gpu.is_empty() => Some(PathBuf::from("/usr/bin/nvidia-smi")),
            "git" if self.has_git => Some(PathBuf::from("/usr/bin/git")),
            _ => None,
        }
    }

    fn file_exists(&self, path: &Path) -> bool {
        if self.system == System::Windows && path.to_string_lossy().ends_with("vulkan-1.dll") {
            return self.vulkan;
        }
        false
    }

    fn path_exists(&self, path: &Path) -> bool {
        if self.system == System::Linux && path.to_string_lossy().contains("libvulkan.so") {
            return self.vulkan;
        }
        self.file_exists(path)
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
        let name = program.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "nvidia-smi" && args.first() == Some(&"--query-gpu=name") {
            return Ok(CommandOutput {
                status: 0,
                stdout: format!("{}\n", self.gpu),
                stderr: String::new(),
            });
        }
        if name == "sysctl" {
            return Ok(CommandOutput {
                status: 0,
                stdout: if self.rosetta { "1\n" } else { "0\n" }.to_string(),
                stderr: String::new(),
            });
        }
        Err(io::Error::new(io::ErrorKind::NotFound, "unexpected command"))
    }

    fn run_command_cancellable(
        &self,
        _program: &Path,
        _args: &[&str],
        _env: &[(&str, &str)],
        _cancel: Option<&CancelToken>,
    ) -> Result<i32, EngineError> {
        panic!("run_command_cancellable should not be called in golden tests");
    }

    fn linux_drm_root(&self) -> PathBuf {
        self.drm_root.clone()
    }

    fn linux_find_vulkan_library(&self) -> bool {
        self.vulkan
    }

    fn windows_display_adapters(&self) -> Vec<(String, String)> {
        self.rows.clone()
    }

    fn runtime_binary_exists(&self, _data_dir: &Path, _target: &str, _exe: &str) -> bool {
        false
    }

    fn free_space(&self, _path: &Path) -> io::Result<u64> {
        Ok(100_000_000_000)
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.http
    }
}

#[derive(Deserialize)]
struct ChooseFixture {
    name: String,
    input: ChooseInput,
    expected: ChooseExpected,
}

#[derive(Deserialize)]
struct ChooseInput {
    system: System,
    nvidia: bool,
    vendors: Vec<Vendor>,
    vulkan: bool,
}

#[derive(Deserialize)]
struct ChooseExpected {
    backend: String,
    vendor: String,
    reason: String,
}

#[test]
fn golden_choose_backend_matches_python_reference() {
    let raw = include_str!("fixtures/choose_backend.json");
    let cases: Vec<ChooseFixture> = serde_json::from_str(raw).expect("valid choose_backend.json");
    assert!(cases.len() >= 12, "expected at least 12 choose_backend cases");

    for case in cases {
        let vendors: BTreeSet<Vendor> = case.input.vendors.into_iter().collect();
        let (backend, vendor, reason) =
            choose_backend(case.input.system, case.input.nvidia, &vendors, case.input.vulkan);
        assert_eq!(backend.as_str(), case.expected.backend, "case {}", case.name);
        assert_eq!(
            vendor.map_or("", Vendor::as_str),
            case.expected.vendor,
            "case {}",
            case.name
        );
        assert_eq!(reason, case.expected.reason, "case {}", case.name);
    }
}

#[derive(Deserialize)]
struct PlanFixture {
    name: String,
    input: PlanInput,
    expected: InstallPlan,
}

#[derive(Deserialize)]
struct PlanInput {
    system: System,
    arch: String,
    gpu: String,
    vendors: Vec<Vendor>,
    rows: Vec<(String, String)>,
    vulkan: bool,
    rosetta: bool,
    has_git: bool,
    requested_backend: Option<String>,
}

#[test]
fn golden_plan_matches_python_reference() {
    let raw = include_str!("fixtures/plan.json");
    let cases: Vec<PlanFixture> = serde_json::from_str(raw).expect("valid plan.json");
    assert!(cases.len() >= 12, "expected at least 12 plan cases");

    let catalog = AssetCatalog::pinned();

    for case in cases {
        let tmp = TempDir::new().expect("tempdir");
        let drm_root = tmp.path().join("drm");
        for (idx, vendor) in case.input.vendors.iter().enumerate() {
            let code = match vendor {
                Vendor::Nvidia => "0x10de\n",
                Vendor::Amd => "0x1002\n",
                Vendor::Intel => "0x8086\n",
                Vendor::Apple => continue,
            };
            let dir = drm_root.join(format!("card{idx}")).join("device");
            fs::create_dir_all(&dir).expect("mkdir drm");
            fs::write(dir.join("vendor"), code).expect("write vendor");
        }

        let host = GoldenHost {
            system: case.input.system,
            arch: case.input.arch,
            gpu: case.input.gpu,
            drm_root,
            rows: case.input.rows,
            vulkan: case.input.vulkan,
            rosetta: case.input.rosetta,
            has_git: case.input.has_git,
            http: PanicHttp,
        };

        let data_dir = tmp.path().join("data");
        let got = plan(&host, &catalog, &data_dir, case.input.requested_backend.as_deref())
            .expect("plan should succeed");
        assert_eq!(got, case.expected, "plan mismatch for case {}", case.name);
    }
}

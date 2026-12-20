//! Planning, completeness markers, installed-state inspection, and engine support info.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::assets::{
    unsloth_cuda_builds, Asset, AssetCatalog, ENGINES, LLAMA_TAG, LLAMA_TARGET, UNSLOTH_TAG,
    UNSLOTH_TARGET,
};
use crate::detect::{detect, resolve_detected, strata_choice, unsloth_build, DetectResult};
use crate::error::EngineError;
use crate::host::{Backend, EngineHost, ReleaseChannel, System};

/// Single planned asset entry in [`InstallPlan`] or [`UnslothPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetStatus {
    pub name: String,
    pub size: u64,
    pub installed: bool,
}

/// Complete install plan for the mainline engine (and optional Strata).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPlan {
    pub system: System,
    pub arch: String,
    pub supported: bool,
    pub backend: String,
    pub vendor: String,
    pub gpu: String,
    pub reason: String,
    pub tag: String,
    pub assets: Vec<AssetStatus>,
    pub download_bytes: u64,
    pub installed_backend: String,
    pub engine_ready: bool,
    pub strata: bool,
    pub notes: Vec<String>,
}

/// Install plan for Unsloth's llama.cpp build.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnslothPlan {
    pub tag: String,
    pub assets: Vec<AssetStatus>,
    pub download_bytes: u64,
    pub ready: bool,
    pub backend: String,
    pub reason: String,
    pub installed: String,
}

/// Combined plan, engine support matrix, and Unsloth plan returned by [`info`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    #[serde(flatten)]
    pub plan: InstallPlan,
    pub engines: Vec<String>,
    pub support: BTreeMap<String, String>,
    pub unsloth: UnslothPlan,
}

/// Validate and normalize a release channel name (`None` / `""` -> `Mainline`).
pub fn release_of(release: Option<&str>) -> Result<ReleaseChannel, EngineError> {
    match release {
        None | Some("") => Ok(ReleaseChannel::Mainline),
        Some(raw) => raw.parse(),
    }
}

/// Return the list of pinned mainline assets needed for `(backend, system, strata)`.
pub fn wanted(
    catalog: &AssetCatalog,
    backend: Backend,
    system: System,
    strata: bool,
) -> Vec<Asset> {
    let mut out = catalog
        .llama
        .get(&(system, backend))
        .cloned()
        .unwrap_or_default();
    if strata {
        if let Some(asset) = catalog.strata.get(&system) {
            out.push(asset.clone());
        }
    }
    out
}

/// Read and trim a `.installed` marker file, returning empty string if missing or unreadable.
pub fn marker(path: &Path) -> String {
    fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Return `true` when every asset in `assets` has a matching `sha256:<hex>` marker in `folder`.
pub fn complete(folder: &Path, assets: &[Asset]) -> bool {
    assets.iter().all(|a| {
        let marker_path = folder.join(format!("{}.installed", a.name));
        marker(&marker_path) == format!("sha256:{}", a.sha256)
    })
}

/// Return the installed mainline backend name (e.g. `"cuda"`, `"cpu"`), or `""` if none.
pub fn installed_backend(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
) -> String {
    let folder = data_dir.join("runtime").join(LLAMA_TARGET);
    let system = host.system();
    for backend in [Backend::Cuda, Backend::Vulkan, Backend::Cpu, Backend::Metal] {
        if let Some(assets) = catalog.llama.get(&(system, backend)) {
            if !assets.is_empty() && complete(&folder, assets) {
                return backend.as_str().to_string();
            }
        }
    }
    String::new()
}

/// Return the installed Unsloth asset filename, or `""` when none is complete.
pub fn unsloth_installed(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
) -> String {
    let folder = data_dir.join("runtime").join(UNSLOTH_TARGET);
    let system = host.system();
    for ((s, _), rows) in &catalog.unsloth {
        if *s == system {
            for asset in rows {
                if complete(&folder, std::slice::from_ref(asset)) {
                    return asset.name.clone();
                }
            }
        }
    }
    for build in unsloth_cuda_builds(system) {
        let asset = build.asset.to_asset();
        if complete(&folder, std::slice::from_ref(&asset)) {
            return asset.name;
        }
    }
    String::new()
}

/// Plan what installing the pinned mainline build (and Strata, where supported) would download.
pub fn plan(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
) -> Result<InstallPlan, EngineError> {
    install_for(host, catalog, data_dir, backend, detect(host))
}

fn install_for(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
    found: DetectResult,
) -> Result<InstallPlan, EngineError> {
    if !found.supported {
        return Ok(InstallPlan {
            system: found.system,
            arch: found.arch,
            supported: false,
            backend: found.backend,
            vendor: found.vendor,
            gpu: found.gpu,
            reason: found.reason,
            tag: LLAMA_TAG.to_string(),
            assets: Vec::new(),
            download_bytes: 0,
            installed_backend: String::new(),
            engine_ready: false,
            strata: false,
            notes: Vec::new(),
        });
    }

    let (chosen, reason) = resolve_detected(&found, backend)?;
    let (strata, notes) = strata_choice(host, chosen, found.system, None);
    let assets: Vec<AssetStatus> = wanted(catalog, chosen, found.system, strata)
        .into_iter()
        .map(|a| {
            let folder = data_dir.join("runtime").join(&a.target);
            let is_installed = complete(&folder, std::slice::from_ref(&a));
            AssetStatus {
                name: a.name,
                size: a.size,
                installed: is_installed,
            }
        })
        .collect();
    let download_bytes = assets
        .iter()
        .filter(|row| !row.installed)
        .map(|row| row.size)
        .sum();
    let ready = host.runtime_binary_exists(data_dir, LLAMA_TARGET, "llama-server.exe");

    Ok(InstallPlan {
        system: found.system,
        arch: found.arch,
        supported: true,
        backend: chosen.as_str().to_string(),
        vendor: found.vendor,
        gpu: found.gpu,
        reason,
        tag: LLAMA_TAG.to_string(),
        assets,
        download_bytes,
        installed_backend: installed_backend(host, catalog, data_dir),
        engine_ready: ready,
        strata,
        notes,
    })
}

/// Plan what installing Unsloth's build would download here, and whether it is ready.
pub fn unsloth_plan(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
) -> Result<UnslothPlan, EngineError> {
    unsloth_for(host, catalog, data_dir, backend, detect(host))
}

fn unsloth_for(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
    found: DetectResult,
) -> Result<UnslothPlan, EngineError> {
    if !found.supported {
        return Ok(UnslothPlan {
            tag: UNSLOTH_TAG.to_string(),
            assets: Vec::new(),
            download_bytes: 0,
            ready: false,
            backend: String::new(),
            reason: found.reason,
            installed: String::new(),
        });
    }

    let (chosen, reason) = resolve_detected(&found, backend)?;
    let (assets, used, note) = unsloth_build(host, catalog, chosen, found.system);
    let rows: Vec<AssetStatus> = assets
        .into_iter()
        .map(|a| {
            let folder = data_dir.join("runtime").join(&a.target);
            let is_installed = complete(&folder, std::slice::from_ref(&a));
            AssetStatus {
                name: a.name,
                size: a.size,
                installed: is_installed,
            }
        })
        .collect();
    let download_bytes = rows
        .iter()
        .filter(|row| !row.installed)
        .map(|row| row.size)
        .sum();
    let ready = host.runtime_binary_exists(data_dir, UNSLOTH_TARGET, "llama-server.exe");

    Ok(UnslothPlan {
        tag: UNSLOTH_TAG.to_string(),
        assets: rows,
        download_bytes,
        ready,
        backend: used.as_str().to_string(),
        reason: if note.is_empty() { reason } else { note },
        installed: unsloth_installed(host, catalog, data_dir),
    })
}

/// Compute per-engine availability explanations matching `runtime.engine_support()`.
pub fn engine_support(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
) -> BTreeMap<String, String> {
    support_for(host, catalog, data_dir, &detect(host))
}

fn support_for(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    info: &DetectResult,
) -> BTreeMap<String, String> {
    let system = host.system();
    let installed = installed_backend(host, catalog, data_dir);
    let cuda = system != System::Macos
        && info.supported
        && (info.backend == "cuda" || installed == "cuda");

    let mut support = BTreeMap::new();
    for engine in ENGINES {
        support.insert(engine.to_string(), String::new());
    }

    for engine in ["Strata", "vLLM"] {
        let msg = if system == System::Macos {
            format!(
                "{engine} needs an NVIDIA GPU on Windows or Linux; on this Mac choose llama.cpp with a GGUF model, or attach a running endpoint."
            )
        } else if !info.supported {
            format!(
                "{engine} is not available on this computer; attach a running endpoint in Connections instead."
            )
        } else if !cuda {
            let label = info
                .parsed_backend()
                .map(Backend::label)
                .unwrap_or("CPU");
            format!(
                "{engine} needs an NVIDIA GPU with a working driver; choose llama.cpp, which uses the {label} build on this computer."
            )
        } else {
            String::new()
        };
        support.insert(engine.to_string(), msg);
    }

    if system == System::Macos || !host.flash_config_exists(data_dir) {
        support.insert(
            "Flash preset".to_string(),
            "Flash preset needs an existing Strata Flash Next launch preset on Windows or Linux; choose llama.cpp instead.".to_string(),
        );
    }

    support
}

/// Return the list of engines supported on this computer in [`ENGINES`] order.
pub fn available_engines(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
) -> Vec<String> {
    let support = engine_support(host, catalog, data_dir);
    ENGINES
        .iter()
        .filter(|engine| support.get(**engine).is_some_and(String::is_empty))
        .map(|engine| (*engine).to_string())
        .collect()
}

/// Return the combined mainline plan, available engines, support map, and Unsloth plan.
pub fn info(
    host: &dyn EngineHost,
    catalog: &AssetCatalog,
    data_dir: &Path,
    backend: Option<&str>,
) -> Result<EngineInfo, EngineError> {
    // Hardware is a snapshot for this request. A rescan takes a new snapshot,
    // while the install, support and alternative builds all see the same GPU.
    let found = detect(host);
    let plan = install_for(host, catalog, data_dir, backend, found.clone())?;
    let support = support_for(host, catalog, data_dir, &found);
    let engines = ENGINES
        .iter()
        .filter(|engine| support.get(**engine).is_some_and(String::is_empty))
        .map(|engine| (*engine).to_string())
        .collect();
    let unsloth = unsloth_for(host, catalog, data_dir, backend, found)?;
    Ok(EngineInfo {
        plan,
        engines,
        support,
        unsloth,
    })
}

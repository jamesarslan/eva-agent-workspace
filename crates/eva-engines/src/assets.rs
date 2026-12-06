//! Pinned release asset tables for llama.cpp (mainline and Unsloth) and Strata.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::host::{Backend, System};

/// Mainline llama.cpp repository, pinned tag, and install folder name.
pub const LLAMA_REPO: &str = "ggml-org/llama.cpp";
pub const LLAMA_TAG: &str = "b12633";
pub const LLAMA_TARGET: &str = "llama-native-b12633";

/// Unsloth llama.cpp repository, pinned tag, and install folder name.
pub const UNSLOTH_REPO: &str = "unslothai/llama.cpp";
pub const UNSLOTH_TAG: &str = "b12649-mix-c7059d6";
pub const UNSLOTH_TARGET: &str = "llama-unsloth-b12649";

/// Strata repository, pinned tag, install folder name, pinned commit, and clone URL.
pub const STRATA_REPO: &str = "Niko1221/Strata";
pub const STRATA_TAG: &str = "v0.2.19";
pub const STRATA_TARGET: &str = "strata-inkling-0.1.65";
pub const STRATA_COMMIT: &str = "c6f6427d9de9016fd92d13e29740f65625261df7";
pub const STRATA_URL: &str = "https://github.com/Niko1221/Strata.git";

/// Supported release channel names.
pub const RELEASES: [&str; 2] = ["mainline", "unsloth"];

/// Supported engine display names in `info()` order.
pub const ENGINES: [&str; 6] = [
    "Auto",
    "Strata",
    "llama.cpp",
    "Flash preset",
    "vLLM",
    "Custom",
];

/// Owned release asset descriptor used across planning, downloads, and updates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub repo: String,
    pub tag: String,
    pub name: String,
    pub target: String,
    pub sha256: String,
    pub size: u64,
}

impl Asset {
    /// Construct a new owned [`Asset`].
    pub fn new(
        repo: impl Into<String>,
        tag: impl Into<String>,
        name: impl Into<String>,
        target: impl Into<String>,
        sha256: impl Into<String>,
        size: u64,
    ) -> Self {
        Self {
            repo: repo.into(),
            tag: tag.into(),
            name: name.into(),
            target: target.into(),
            sha256: sha256.into(),
            size,
        }
    }

    /// GitHub release download URL for this asset.
    pub fn download_url(&self) -> String {
        format!(
            "https://github.com/{}/releases/download/{}/{}",
            self.repo, self.tag, self.name
        )
    }
}

/// Compile-time static asset entry in the pinned tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedAsset {
    pub repo: &'static str,
    pub tag: &'static str,
    pub name: &'static str,
    pub target: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

impl PinnedAsset {
    /// Convert this static entry into an owned [`Asset`].
    pub fn to_asset(self) -> Asset {
        Asset {
            repo: self.repo.to_string(),
            tag: self.tag.to_string(),
            name: self.name.to_string(),
            target: self.target.to_string(),
            sha256: self.sha256.to_string(),
            size: self.size,
        }
    }
}

/// One CUDA build of Unsloth's release, matching its `llama-prebuilt-manifest.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CudaBuild {
    pub asset: PinnedAsset,
    pub line: &'static str,
    pub coverage: &'static str,
    pub min_sm: u16,
    pub max_sm: u16,
    pub sms: &'static [u16],
}

const fn llama(name: &'static str, sha256: &'static str, size: u64) -> PinnedAsset {
    PinnedAsset {
        repo: LLAMA_REPO,
        tag: LLAMA_TAG,
        name,
        target: LLAMA_TARGET,
        sha256,
        size,
    }
}

const fn unsloth(name: &'static str, sha256: &'static str, size: u64) -> PinnedAsset {
    PinnedAsset {
        repo: UNSLOTH_REPO,
        tag: UNSLOTH_TAG,
        name,
        target: UNSLOTH_TARGET,
        sha256,
        size,
    }
}

const fn strata(name: &'static str, sha256: &'static str, size: u64) -> PinnedAsset {
    PinnedAsset {
        repo: STRATA_REPO,
        tag: STRATA_TAG,
        name,
        target: STRATA_TARGET,
        sha256,
        size,
    }
}

/// Pinned mainline llama.cpp assets grouped by `(System, Backend)`.
pub const PINNED_LLAMA: &[((System, Backend), &[PinnedAsset])] = &[
    (
        (System::Windows, Backend::Cuda),
        &[
            llama(
                "llama-b12633-bin-win-cuda-13.5-x64.zip",
                "5fadbb7d1f4b7e612f77c7b626c60445d5d1fc9d990425ee7f37d5f17a8c68ad",
                225_649_717,
            ),
            llama(
                "cudart-llama-bin-win-cuda-13.5-x64.zip",
                "c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba",
                426_314_199,
            ),
        ],
    ),
    (
        (System::Windows, Backend::Vulkan),
        &[llama(
            "llama-b12633-bin-win-vulkan-x64.zip",
            "720d59998a51423a1c50c99326a5d5358b80e89d75f8fdafc50a26479d1bad68",
            38_877_434,
        )],
    ),
    (
        (System::Windows, Backend::Cpu),
        &[llama(
            "llama-b12633-bin-win-cpu-x64.zip",
            "bad9fe0c1b554bcb1ce5630d66ad34a2285a8b390400513cc02f56feafd62c8e",
            25_038_006,
        )],
    ),
    (
        (System::Linux, Backend::Cuda),
        &[
            llama(
                "llama-b12633-bin-ubuntu-cuda-13.5-x64.tar.gz",
                "d1078e7581e9a681c2b2cce0ba8ca841ef554b242627425a1d7ee0a0bbfb5267",
                224_449_189,
            ),
            llama(
                "cudart-llama-b12633-bin-ubuntu-cuda-13.5-x64.tar.gz",
                "96bc888cb8ad7b19e3c9f67050258af16860b47e74124e274128337c110cba6e",
                444_078_909,
            ),
        ],
    ),
    (
        (System::Linux, Backend::Vulkan),
        &[llama(
            "llama-b12633-bin-ubuntu-vulkan-x64.tar.gz",
            "33223bb1f421eb4120210fc61648acf1f7ba8deece1183c63af417c80a9ff013",
            36_909_894,
        )],
    ),
    (
        (System::Linux, Backend::Cpu),
        &[llama(
            "llama-b12633-bin-ubuntu-x64.tar.gz",
            "9c4a2c1bd1437f22831e0b56cc75329b321bac87225ffb5c83cd8d13b1f44fa2",
            23_225_608,
        )],
    ),
    (
        (System::Macos, Backend::Metal),
        &[llama(
            "llama-b12633-bin-macos-arm64.tar.gz",
            "99657876053df9004753d92075813bbb3b484e79f8a402809b51d00c8c540062",
            16_600_069,
        )],
    ),
];

/// Pinned Strata binary assets by OS (Windows and Linux CUDA only).
pub const PINNED_STRATA: &[(System, PinnedAsset)] = &[
    (
        System::Windows,
        strata(
            "strata-inkling-0.1.65-windows-x86_64-cuda-cuda13.tar.gz",
            "484e7d39d8767b40ac3a946432effaf3874e8ff04660c873a0fe97d6d758a5df",
            411_426_893,
        ),
    ),
    (
        System::Linux,
        strata(
            "strata-inkling-0.1.65-linux-x86_64-cuda-cuda13.tar.gz",
            "b5131c902915851098dce383c88b1c4a7418aa2a5047892882e86f6a369dbf86",
            432_654_826,
        ),
    ),
];

/// Pinned non-CUDA Unsloth llama.cpp assets grouped by `(System, Backend)`.
pub const PINNED_UNSLOTH: &[((System, Backend), &[PinnedAsset])] = &[
    (
        (System::Macos, Backend::Metal),
        &[unsloth(
            "llama-b12649-mix-c7059d6-bin-macos-arm64.tar.gz",
            "4e2629c4bf538eb22a75a7e6a7f07cbab606d19f44f8846428df5ce9088267f9",
            13_205_152,
        )],
    ),
    (
        (System::Linux, Backend::Vulkan),
        &[unsloth(
            "app-b12649-mix-c7059d6-linux-x64-vulkan.tar.gz",
            "debe9f926cfb495731ceae96ed812f4e54eed308ac13e18884c3bcf101d2abee",
            32_911_246,
        )],
    ),
    (
        (System::Linux, Backend::Cpu),
        &[unsloth(
            "app-b12649-mix-c7059d6-linux-x64-cpu.tar.gz",
            "510597b6aec3a49cdefb74843cfd9f2844dbf6ae6455cb363f49a5c46e368734",
            19_227_234,
        )],
    ),
    (
        (System::Windows, Backend::Vulkan),
        &[unsloth(
            "app-b12649-mix-c7059d6-windows-x64-vulkan.zip",
            "38f217096d87539a4274d39384854d06f9430f5a270e2c6c7c2892953be09a3b",
            28_679_193,
        )],
    ),
    (
        (System::Windows, Backend::Cpu),
        &[unsloth(
            "app-b12649-mix-c7059d6-windows-x64-cpu.zip",
            "25416ff13c7a264536e766dff54a8b3520c15b212c810ab49267483940db4db7",
            21_480_025,
        )],
    ),
];

pub const SM_LEGACY: &[u16] = &[50, 52, 60, 61];
pub const SM_OLDER_12: &[u16] = &[70, 75, 80, 86, 89];
pub const SM_OLDER_13: &[u16] = &[75, 80, 86, 89];
pub const SM_NEWER: &[u16] = &[86, 89, 90, 100, 103, 120];
pub const SM_PORTABLE_12: &[u16] = &[70, 75, 80, 86, 89, 90, 100, 103, 120];
pub const SM_PORTABLE_13: &[u16] = &[75, 80, 86, 89, 90, 100, 103, 120];

const fn cuda_build(
    name: &'static str,
    line: &'static str,
    coverage: &'static str,
    sha256: &'static str,
    size: u64,
    sms: &'static [u16],
) -> CudaBuild {
    CudaBuild {
        asset: unsloth(name, sha256, size),
        line,
        coverage,
        min_sm: sms[0],
        max_sm: sms[sms.len() - 1],
        sms,
    }
}

/// Pinned Unsloth CUDA builds for Linux x64.
pub const UNSLOTH_CUDA_LINUX: &[CudaBuild] = &[
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda13-older.tar.gz",
        "cuda13",
        "older",
        "8494a43a8fd079eaf9b06aa7a2518f21a2e9c0037e2bc0d7c52cde0b316e1431",
        259_382_803,
        SM_OLDER_13,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda13-newer.tar.gz",
        "cuda13",
        "newer",
        "eb4b6517a20572c3c93dbca1bc6c35ab9d5d930fe73aa1bb152087944295dfd5",
        320_123_073,
        SM_NEWER,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda13-portable.tar.gz",
        "cuda13",
        "portable",
        "ceaa18c2dd2a2343afc3414691857564b0388d4c7317c332175eba2a47ce831f",
        440_439_613,
        SM_PORTABLE_13,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda12-legacy.tar.gz",
        "cuda12",
        "legacy",
        "ec7dc7c5ff2062a305a214f3e9452554481977e8d7eeda4283837e0a0ff5cb13",
        51_225_797,
        SM_LEGACY,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda12-older.tar.gz",
        "cuda12",
        "older",
        "dfaf3c85bfaafa16627621a0501178a4c2fb7949cf1490b4d597418fb31c3c42",
        313_676_010,
        SM_OLDER_12,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda12-newer.tar.gz",
        "cuda12",
        "newer",
        "8cd3ba04b71073ebddb788acaeea4e4db20ac0d775d4d7f211abb5bcc7bba0d8",
        322_461_748,
        SM_NEWER,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-linux-x64-cuda12-portable.tar.gz",
        "cuda12",
        "portable",
        "63f031751927fb06894928e18bf46e7f164c555b8807c8ac4e963e6a37c6d42c",
        496_598_473,
        SM_PORTABLE_12,
    ),
];

/// Pinned Unsloth CUDA builds for Windows x64.
pub const UNSLOTH_CUDA_WINDOWS: &[CudaBuild] = &[
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda13-older.zip",
        "cuda13",
        "older",
        "3aee4d68e564f5f1307cf0eba968add78404b8cc6a642cf9cbcbe0c3d4bdf5f5",
        254_865_469,
        SM_OLDER_13,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda13-newer.zip",
        "cuda13",
        "newer",
        "5d77edf5aea50cf21ee8e7bb4e88159f134c6d89bafb38449f60eb0f329d7578",
        315_363_185,
        SM_NEWER,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda13-portable.zip",
        "cuda13",
        "portable",
        "9190abc39f70d3d4e9f6d76e77daecff94af56448a3ce075335eae0c8d988699",
        435_755_740,
        SM_PORTABLE_13,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda12-legacy.zip",
        "cuda12",
        "legacy",
        "43b726ed9d9328eb1a9b5e163c60cf01ac98cda97c50e12e942e50d9e138b33e",
        46_555_292,
        SM_LEGACY,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda12-older.zip",
        "cuda12",
        "older",
        "1bde79ab7182c27f9f7976847011ce7ef7dc9f0ea4ddede7c0ddf5360b070b7e",
        309_328_776,
        SM_OLDER_12,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda12-newer.zip",
        "cuda12",
        "newer",
        "20d7c664d41ede068e5526aaaa70c078b362168f7a2c98622d414f69020511bf",
        318_089_207,
        SM_NEWER,
    ),
    cuda_build(
        "app-b12649-mix-c7059d6-windows-x64-cuda12-portable.zip",
        "cuda12",
        "portable",
        "2374ae22658c4e761b1a036fe069f6b5ad45a272e0e909c9cd73362a97b697c1",
        492_042_743,
        SM_PORTABLE_12,
    ),
];

/// Executable base name (without `.exe`) expected inside an installed engine folder.
pub fn program_for_repo(repo: &str) -> Option<&'static str> {
    match repo {
        LLAMA_REPO | UNSLOTH_REPO => Some("llama-server"),
        STRATA_REPO => Some("strata-inkling"),
        _ => None,
    }
}

/// Look up pinned mainline llama.cpp assets for `(system, backend)`.
pub fn pinned_llama(system: System, backend: Backend) -> &'static [PinnedAsset] {
    PINNED_LLAMA
        .iter()
        .find(|((s, b), _)| *s == system && *b == backend)
        .map(|(_, assets)| *assets)
        .unwrap_or(&[])
}

/// Look up the pinned Strata asset for `system`, if supported.
pub fn pinned_strata(system: System) -> Option<PinnedAsset> {
    PINNED_STRATA
        .iter()
        .find(|(s, _)| *s == system)
        .map(|(_, asset)| *asset)
}

/// Look up pinned non-CUDA Unsloth assets for `(system, backend)`.
pub fn pinned_unsloth(system: System, backend: Backend) -> &'static [PinnedAsset] {
    PINNED_UNSLOTH
        .iter()
        .find(|((s, b), _)| *s == system && *b == backend)
        .map(|(_, assets)| *assets)
        .unwrap_or(&[])
}

/// Look up pinned Unsloth CUDA builds for `system`.
pub fn unsloth_cuda_builds(system: System) -> &'static [CudaBuild] {
    match system {
        System::Linux => UNSLOTH_CUDA_LINUX,
        System::Windows => UNSLOTH_CUDA_WINDOWS,
        System::Macos => &[],
    }
}

/// Mutable-free owned asset table used by planning and installation.
///
/// Defaults to [`AssetCatalog::pinned`], and allows tests to substitute small synthetic
/// archives without mutating process-global state.
#[derive(Debug, Clone)]
pub struct AssetCatalog {
    pub llama: BTreeMap<(System, Backend), Vec<Asset>>,
    pub strata: BTreeMap<System, Asset>,
    pub unsloth: BTreeMap<(System, Backend), Vec<Asset>>,
}

impl Default for AssetCatalog {
    fn default() -> Self {
        Self::pinned()
    }
}

impl AssetCatalog {
    /// Build a catalog populated from the compile-time pinned tables.
    pub fn pinned() -> Self {
        let mut llama = BTreeMap::new();
        for &((system, backend), rows) in PINNED_LLAMA {
            llama.insert(
                (system, backend),
                rows.iter().map(|a| a.to_asset()).collect(),
            );
        }
        let mut strata = BTreeMap::new();
        for &(system, asset) in PINNED_STRATA {
            strata.insert(system, asset.to_asset());
        }
        let mut unsloth = BTreeMap::new();
        for &((system, backend), rows) in PINNED_UNSLOTH {
            unsloth.insert(
                (system, backend),
                rows.iter().map(|a| a.to_asset()).collect(),
            );
        }
        Self {
            llama,
            strata,
            unsloth,
        }
    }
}

//! Host trait abstracting machine access (engines, downloads, disk space, and catalogs)
//! so tests can run completely offline with fakes and temporary folders.

use eva_catalog::{
    Catalog, CatalogFs, DiskSpace, DownloadRegistry, EngineArgsPolicy, HttpClient, RealFs,
    SystemDiskSpace, UreqHttpClient, DEFAULT_HUB,
};
use eva_engines::{AssetCatalog, EngineHost, RealHost};

use crate::types::PackError;

/// External dependencies required to plan and apply packs.
pub trait PackHost {
    /// Host used by `eva-engines` for backend detection and runtime installation.
    fn engine_host(&self) -> &dyn EngineHost;

    /// HTTP client used by `eva-catalog` for model downloads.
    fn http_client(&self) -> &dyn HttpClient;

    /// Free disk space provider used during planning and model downloads.
    fn disk_space(&self) -> &dyn DiskSpace;

    /// Filesystem inspection provider used to check existing model and kit files.
    fn catalog_fs(&self) -> &dyn CatalogFs;

    /// Model catalog to pick from. Defaults to the built-in `eva-catalog`.
    fn model_catalog(&self) -> Result<Catalog, PackError> {
        eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll)
            .map_err(|err| PackError::Catalog(err.to_string()))
    }

    /// Engine asset catalog to plan and install from. Defaults to `eva-engines`' pinned set.
    fn engine_catalog(&self) -> AssetCatalog {
        AssetCatalog::pinned()
    }

    /// Base URL for model downloads. Defaults to `eva_catalog::DEFAULT_HUB`.
    fn download_hub_base(&self) -> &str {
        DEFAULT_HUB
    }

    /// Optional isolated download registry (tests can supply one to avoid global contention).
    fn download_registry(&self) -> Option<&DownloadRegistry> {
        None
    }

    /// Monotonic clock instant used for honest download time-left estimates.
    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }
}

/// Real-machine implementation of [`PackHost`].
pub struct RealPackHost {
    engine: RealHost,
    http: UreqHttpClient,
    disk: SystemDiskSpace,
    fs: RealFs,
}

impl Default for RealPackHost {
    fn default() -> Self {
        Self::new()
    }
}

impl RealPackHost {
    /// Construct a host backed by the real OS, network, and filesystem.
    pub fn new() -> Self {
        Self {
            engine: RealHost::new(),
            http: UreqHttpClient::new(),
            disk: SystemDiskSpace,
            fs: RealFs,
        }
    }
}

impl PackHost for RealPackHost {
    fn engine_host(&self) -> &dyn EngineHost {
        &self.engine
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.http
    }

    fn disk_space(&self) -> &dyn DiskSpace {
        &self.disk
    }

    fn catalog_fs(&self) -> &dyn CatalogFs {
        &self.fs
    }
}

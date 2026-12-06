//! Chooses, downloads, verifies, and installs the local model server build that suits a computer.
#![forbid(unsafe_code)]

pub mod assets;
pub mod detect;
pub mod error;
pub mod git;
pub mod host;
pub mod install;
pub mod plan;
pub mod serve;
pub mod unpack;
pub mod updates;

pub use assets::{
    pinned_llama, pinned_strata, pinned_unsloth, program_for_repo, unsloth_cuda_builds, Asset,
    AssetCatalog, CudaBuild, PinnedAsset, ENGINES, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET,
    PINNED_LLAMA, PINNED_STRATA, PINNED_UNSLOTH, RELEASES, SM_LEGACY, SM_NEWER, SM_OLDER_12,
    SM_OLDER_13, SM_PORTABLE_12, SM_PORTABLE_13, STRATA_COMMIT, STRATA_REPO, STRATA_TAG,
    STRATA_TARGET, STRATA_URL, UNSLOTH_CUDA_LINUX, UNSLOTH_CUDA_WINDOWS, UNSLOTH_REPO,
    UNSLOTH_TAG, UNSLOTH_TARGET,
};
pub use detect::{
    choose_backend, cuda_lines, detect, linux_adapters_in, nvidia_cuda, nvidia_gpu,
    resolve_backend, rosetta, smi, strata_choice, unsloth_build, unsloth_cuda, vendors_from,
    vulkan_loader, DetectResult,
};
pub use error::{EngineError, CANCELLED_MESSAGE};
pub use eva_catalog::{CancelToken, HttpClient, HttpError, HttpStream, UreqHttpClient};
pub use git::{git_clone, revision, strata_source};
pub use host::{
    find_runtime_binary, find_runtime_binary_path, parse_linux_proc_stat,
    parse_linux_vm_rss_bytes, parse_windows_reg_query, Backend, CommandOutput, EngineHost,
    ProcessIdentity, RealHost, ReleaseChannel, System, Vendor, DISPLAY_CLASS, VULKAN_PATHS,
    WSL_NVIDIA_SMI,
};
pub use install::{fetch, install, InstallOptions, InstallResult, ProgressEvent};
pub use plan::{
    available_engines, complete, engine_support, info, installed_backend, marker, plan,
    release_of, unsloth_installed, unsloth_plan, wanted, AssetStatus, EngineInfo, InstallPlan,
    UnslothPlan,
};
pub use serve::{
    build_llama_command, build_llama_env, find_llama_server, generate_api_key, is_same_process,
    key_file_path, log_path, read_log_tail, read_record, record_path, server_status,
    server_status_with_keys, start_server, start_server_with_keys, stop_server, LogTail,
    ServeError, ServeKeyStore, ServeRecord, ServeStartOutcome, ServeStartRequest, ServeStatus,
    StaleReason, StopOutcome, DEFAULT_LOG_TAIL_LINES, DEFAULT_READY_TIMEOUT_SECS,
    DEFAULT_SERVE_PORT, LLAMA_SERVER_EXE, PROGRESS_INTERVAL_SECS, SERVE_KEY_BYTES, SERVE_VAULT_KEY,
};
pub use unpack::{clear, gutted, is_scratch_name, move_into_place, needs_clear, sweep, unpack};
pub use updates::{is_safe_name, newest_assets, pick, record_update};

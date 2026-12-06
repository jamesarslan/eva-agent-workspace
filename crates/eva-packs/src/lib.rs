//! What Eva sets up for a use case, fetched only when the user chooses it.
//!
//! `eva-packs` coordinates `eva-engines`, `eva-catalog`, `eva-recommend`, `eva-hardware`,
//! `eva-kits`, and `eva-plugins` in a plan-then-apply flow:
//!
//! 1. Choose a built-in [`Pack`] (via [`builtin_packs`] or [`get_pack`]).
//! 2. Build a [`PackPlan`] with [`plan_pack`] against the machine's hardware and folders.
//! 3. Execute the plan with [`apply_pack`], receiving [`PackProgress`] updates and supporting
//!    cancellation and resuming.
//! 4. Inspect installed state with [`list_packs`] and remove unshared files with [`remove_pack`].
#![forbid(unsafe_code)]

pub mod apply;
pub mod builtin;
pub mod host;
pub mod plan;
pub mod state;
pub mod types;

pub use apply::apply_pack;
pub use builtin::{builtin_packs, get_pack, validate_pack};
pub use eva_catalog::CancelToken;
pub use host::{PackHost, RealPackHost};
pub use plan::{hardware_to_recommend, plan_pack};
pub use state::{list_packs, load_registry, registry_path, remove_pack, save_registry};
pub use types::{
    format_bytes, ApplyReport, ExistingLocalModel, InstalledPackRecord, KeptSharedFile,
    LocalModelOutcome, ModelKind, Pack, PackError, PackOptions, PackPlan, PackProgress, PackRef,
    PackState, PackStatus, PackStep, PacksRegistry, RemoveReport, StepKind, StepOutcome,
    StepReport, TotalBytes, JARGON_DENY_LIST, PACKS_RECORD_FILE, PACKS_SCHEMA_VERSION,
};

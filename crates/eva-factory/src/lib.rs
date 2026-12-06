//! Code factory recipes, autonomy levels, folder trust, run limits, and `wb` engine mapping.
#![forbid(unsafe_code)]

pub mod engine;
pub mod graph;
pub mod import;
pub mod makers;
pub mod recipe;
pub mod store;

use std::fmt;

pub use engine::{
    build_wb_run_plan, parse_wb_capabilities, CommandOutput, FactoryHost, RealFactoryHost,
    WbCapabilities, WbRunPlan,
};
pub use graph::{
    build_graph, build_graph_at_level, build_graph_with_capabilities, render_tree, FactoryGraph, GraphLink, GraphNode,
};
pub use eva_worklevel::{Refusal as WorkLevelRefusal, WorkLevel};
pub use import::import_factory_from_folder;
pub use makers::{
    built_in_makers, scaffold_mcp_server, scaffold_skill, BuiltInMaker, MakerBlueprint,
    McpMakerScaffold, SkillMakerResult,
};
pub use recipe::{
    default_protected_paths, validate_factory_name, DeliverConfig, DeliverMode, ExtraStages,
    FactoryLevel, FactoryRecipe, LimitsConfig, SharedFolderRecipe, RECIPE_VERSION,
};
pub use store::{
    FactoryState, FactoryStore, FolderDiff, FolderSyncStatus, RunLedger, RunRecord, RunStatus,
    TrustStore,
};

/// Visible marker included in every output about an Autonomous factory.
pub const AUTONOMOUS_MARK: &str = "[AUTONOMOUS]";

/// Error type with plain, single-sentence user-facing messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactoryError(pub String);

impl FactoryError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl fmt::Display for FactoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FactoryError {}

impl From<std::io::Error> for FactoryError {
    fn from(err: std::io::Error) -> Self {
        Self(format!("File system operation failed: {err}."))
    }
}

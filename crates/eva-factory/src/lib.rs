//! Code factory recipes, autonomy levels, folder trust, run limits, and `wb` engine mapping.
#![forbid(unsafe_code)]

pub mod engine;
pub mod graph;
pub mod import;
pub mod makers;
pub mod recipe;
pub mod store;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// Strip the Windows extended-length verbatim path prefix (`\\?\` or `\\?\UNC\`).
pub fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        if let Some(unc) = rest
            .strip_prefix(r"UNC\")
            .or_else(|| rest.strip_prefix(r"unc\"))
        {
            format!(r"\\{unc}")
        } else {
            rest.to_string()
        }
    } else {
        path.to_string()
    }
}

/// Canonicalize `path` (falling back to `path` as-is) and strip any Windows `\\?\` prefix.
pub fn clean_canonical_path(path: &Path) -> PathBuf {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    if raw.starts_with(r"\\?\") {
        PathBuf::from(strip_verbatim_prefix(&raw))
    } else {
        resolved
    }
}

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
    FactoryLevel, FactoryRecipe, LimitsConfig, ProofConfig, SharedFolderRecipe, RECIPE_VERSION,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_prefix_handles_drive_unc_and_plain_paths() {
        assert_eq!(
            strip_verbatim_prefix(r"\\?\C:\Users\demo\project"),
            r"C:\Users\demo\project"
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\UNC\server\share\project"),
            r"\\server\share\project"
        );
        assert_eq!(
            strip_verbatim_prefix(r"\\?\unc\server\share\project"),
            r"\\server\share\project"
        );
        assert_eq!(strip_verbatim_prefix("/tmp/project"), "/tmp/project");
        assert_eq!(
            strip_verbatim_prefix(r"C:\Users\demo\project"),
            r"C:\Users\demo\project"
        );
    }

    #[test]
    fn clean_canonical_path_removes_windows_verbatim_prefix() {
        let dir = std::env::temp_dir();
        let cleaned = clean_canonical_path(&dir);
        let text = cleaned.to_string_lossy();
        assert!(
            !text.starts_with(r"\\?\"),
            "clean_canonical_path must not keep verbatim prefix: {text}"
        );
    }
}

//! Starter kits: ready-made parts for one kind of work, checked and planned before anything is written.
#![forbid(unsafe_code)]

pub mod brief;
pub mod detect;
pub mod env;
pub mod freehand;
pub mod front_matter;
pub mod paths;
pub mod plan;
pub mod types;
pub mod validate;

use std::path::Path;

pub use env::{HostEnv, RealEnv};
pub use freehand::{
    all_freehand_assets, install_freehand_batteries, is_qwen_thinking_model,
    normalize_eva_mcp_url, write_local_model_config, FreehandBatteryAsset, FreehandInstallOpts,
    FreehandMcpTransport, InstallReport, DEFAULT_EVA_TOKEN_ENV, DEFAULT_MCP_SERVER_NAME,
    DEFAULT_POST_BASH_TIMEOUT_S, DEFAULT_PRE_BASH_HOOK, DEFAULT_PRE_BASH_TIMEOUT_S,
};
pub use plan::fill;
pub use types::{
    BuiltinEntry, DetectResult, DetectRules, InstalledCheck, Kit, KitError, KitSummary, McpEntry,
    McpRow, Plan, PlanAction, PlanItem, PlanItemKind, PlanOptions, PlanServerRow, PlanSkillRow,
    PlatformCommand, PlatformsSpec, Rule, ServerEntry, SkillData, SkillMeta, SkillSpec,
    SkillSummary, BAD_AGENT, BAD_CHOICE, BAD_PLAN, CAPS, HARNESSES, MAX_BODY_LINES, MAX_KIT,
    MAX_KIT_FILE, MAX_NESTING, MAX_PACKAGE, MAX_RULES, MAX_SERVERS, MAX_SKILLS, MAX_SKILL_FILES,
    NO_COMMAND, NO_KIT, ORDER, PLATFORMS, PROJECT_FILE, LEGACY_PROJECT_FILE, SCAN_CAP, SCAN_DEPTH,
    TOOLS,
};
pub use validate::{clean_server, load_kit, load_kit_from_dir, portable_issues, CleanServer};

/// Summarize a loaded `Kit` for listing, using `env` for platform/installed status.
fn kit_summary(kit: &Kit, env: &dyn HostEnv) -> KitSummary {
    KitSummary {
        id: kit.id.clone(),
        label: kit.label.clone(),
        summary: kit.summary.clone(),
        works_with: kit.works_with.clone(),
        version: kit.version.clone(),
        agents_md_lines: kit.agents_md.lines().count(),
        skills: validate::list_skills_of_kit(kit),
        mcp: kit
            .mcp
            .iter()
            .filter(|e| validate::entry_visible(e, env))
            .map(|e| validate::mcp_row(e, env))
            .collect(),
    }
}

/// List all bundled starter kits using the real host environment.
pub fn list_kits() -> Vec<KitSummary> {
    list_kits_with_env(&RealEnv)
}

/// List all bundled starter kits using a custom `HostEnv`.
pub fn list_kits_with_env(env: &dyn HostEnv) -> Vec<KitSummary> {
    validate::catalog_bundled()
        .iter()
        .map(|k| kit_summary(k, env))
        .collect()
}

/// List all valid starter kits in `root` using a custom `HostEnv`.
pub fn list_kits_from_dir(root: &Path, env: &dyn HostEnv) -> Vec<KitSummary> {
    validate::catalog_from_dir(root)
        .iter()
        .map(|k| kit_summary(k, env))
        .collect()
}

/// List the offered skills (name and front-matter description) inside a bundled kit.
pub fn list_skills(kit_id: &str) -> Result<Vec<SkillSummary>, KitError> {
    let kit = load_kit(kit_id)?;
    Ok(validate::list_skills_of_kit(&kit))
}

/// List the offered skills inside a kit loaded from `root`.
pub fn list_skills_from_dir(root: &Path, kit_id: &str) -> Result<Vec<SkillSummary>, KitError> {
    let kit = load_kit_from_dir(root, kit_id)?;
    Ok(validate::list_skills_of_kit(&kit))
}

/// Load a single skill (front-matter description and all relative files) from a bundled kit.
pub fn load_skill(kit_id: &str, skill_name: &str) -> Result<SkillData, KitError> {
    let kit = load_kit(kit_id)?;
    validate::load_skill_from_kit(&kit, skill_name)
}

/// Load a single skill from a kit under `root`.
pub fn load_skill_from_dir(
    root: &Path,
    kit_id: &str,
    skill_name: &str,
) -> Result<SkillData, KitError> {
    let kit = load_kit_from_dir(root, kit_id)?;
    validate::load_skill_from_kit(&kit, skill_name)
}

/// Suggest a starter kit for `workspace` using the bundled kits.
pub fn detect(workspace: &Path) -> Result<DetectResult, KitError> {
    let catalog = validate::catalog_bundled();
    detect::detect_default_cap(workspace, &catalog)
}

/// Suggest a starter kit for `workspace` using kits loaded from `root`.
pub fn detect_from_dir(workspace: &Path, root: &Path) -> Result<DetectResult, KitError> {
    let catalog = validate::catalog_from_dir(root);
    detect::detect_default_cap(workspace, &catalog)
}

/// Plan what a bundled starter kit would write into `workspace` for `harness`.
pub fn plan(
    workspace: &Path,
    kit_id: &str,
    harness: &str,
    options: &PlanOptions,
) -> Result<Plan, KitError> {
    plan_with_env(workspace, kit_id, harness, options, &RealEnv)
}

/// Plan what a bundled starter kit would write into `workspace` using a custom `HostEnv`.
pub fn plan_with_env(
    workspace: &Path,
    kit_id: &str,
    harness: &str,
    options: &PlanOptions,
    env: &dyn HostEnv,
) -> Result<Plan, KitError> {
    let kit = load_kit(kit_id)?;
    plan::plan_kit(&kit, workspace, harness, options, env)
}

/// Plan what a starter kit loaded from `root` would write into `workspace` using a custom `HostEnv`.
pub fn plan_from_dir(
    root: &Path,
    workspace: &Path,
    kit_id: &str,
    harness: &str,
    options: &PlanOptions,
    env: &dyn HostEnv,
) -> Result<Plan, KitError> {
    let kit = load_kit_from_dir(root, kit_id)?;
    plan::plan_kit(&kit, workspace, harness, options, env)
}

//! Recipe data model, validation, protected paths, and shareable folder subset.

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::FactoryError;
use eva_worklevel::{check_ceiling, Refusal, WorkLevel};

/// Current recipe file format version.
pub const RECIPE_VERSION: u32 = 1;

/// Autonomy level of a code factory. Ordered: Guarded < Assisted < Autonomous.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FactoryLevel {
    /// Plan is shown and approved before any change; 1 repair pass; own branch.
    #[default]
    Guarded,
    /// Builds without asking; up to 3 repair passes; own branch.
    Assisted,
    /// Builds without asking; concurrent runs up to limits; may merge into named branch.
    Autonomous,
}

impl FactoryLevel {
    /// Human-readable display word shown to users.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Guarded => "Guarded",
            Self::Assisted => "Assisted",
            Self::Autonomous => "Autonomous",
        }
    }

    /// Lowercase CLI/TOML token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guarded => "guarded",
            Self::Assisted => "assisted",
            Self::Autonomous => "autonomous",
        }
    }

    /// Parse from CLI/user input (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self, FactoryError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "guarded" => Ok(Self::Guarded),
            "assisted" => Ok(Self::Assisted),
            "autonomous" => Ok(Self::Autonomous),
            other => Err(FactoryError::new(format!(
                "Unknown factory level '{other}'; expected guarded, assisted, or autonomous."
            ))),
        }
    }

    /// Default repair passes when creating or switching to this level.
    pub fn default_repair_passes(self) -> u32 {
        match self {
            Self::Guarded => 1,
            Self::Assisted => 3,
            Self::Autonomous => 3,
        }
    }

    /// Effective repair passes for a run at this level.
    pub fn effective_repair_passes(self, configured: u32) -> u32 {
        match self {
            Self::Guarded => 1,
            Self::Assisted => configured.clamp(1, 3),
            Self::Autonomous => configured.max(1),
        }
    }

    /// The computer's safety level this factory level needs: Guarded needs Safe, Assisted needs
    /// Balanced, Autonomous needs Turbo.
    pub fn needs_work_level(self) -> WorkLevel {
        match self {
            Self::Guarded => WorkLevel::Safe,
            Self::Assisted => WorkLevel::Balanced,
            Self::Autonomous => WorkLevel::Turbo,
        }
    }

    /// The highest factory level a safety level allows.
    pub fn highest_for(work: WorkLevel) -> Self {
        match work {
            WorkLevel::Safe => Self::Guarded,
            WorkLevel::Balanced => Self::Assisted,
            WorkLevel::Turbo => Self::Autonomous,
        }
    }

    /// The level a factory really runs at on a computer at `work`: never above the ceiling.
    pub fn capped(self, work: WorkLevel) -> Self {
        self.min(Self::highest_for(work))
    }

    /// Refuse choosing this level when the computer's safety level is lower than it needs.
    pub fn check_allowed(self, work: WorkLevel) -> Result<(), Refusal> {
        let what = match self {
            Self::Guarded => "A Guarded factory",
            Self::Assisted => "An Assisted factory",
            Self::Autonomous => "An Autonomous factory",
        };
        check_ceiling(work, self.needs_work_level(), what)
    }

    /// Plain note when a stored level is above what the computer allows, else `None`.
    pub fn capped_note(self, work: WorkLevel) -> Option<String> {
        let effective = self.capped(work);
        (effective != self).then(|| {
            format!(
                "Saved as {} but runs as {} because this computer is at the {} level.",
                self.display_name(),
                effective.display_name(),
                work.title()
            )
        })
    }

    /// Corresponding `wb run --mode` value.
    pub fn wb_mode(self) -> &'static str {
        match self {
            Self::Guarded => "hands-on",
            Self::Assisted => "default",
            Self::Autonomous => "dark",
        }
    }
}

impl fmt::Display for FactoryLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

/// Where finished work lands after checks and guard pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DeliverMode {
    /// Land on the run's own branch.
    #[default]
    Branch,
    /// Merge into a named branch (requires `--merge-into` and `--protect`).
    Merge,
}

/// Delivery configuration for a factory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DeliverConfig {
    #[serde(default)]
    pub mode: DeliverMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_branch: Option<String>,
    #[serde(default)]
    pub merge_to_main: bool,
}

impl DeliverConfig {
    pub fn own_branch() -> Self {
        Self {
            mode: DeliverMode::Branch,
            target_branch: None,
            merge_to_main: false,
        }
    }

    /// Returns the target branch if merge delivery is configured.
    pub fn merge_target(&self) -> Option<&str> {
        if self.mode == DeliverMode::Merge {
            self.target_branch
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        } else {
            None
        }
    }
}

/// Resource and rate limits for a factory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LimitsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes_per_run: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_at_once: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_per_day: Option<u32>,
}

impl LimitsConfig {
    /// Autonomous factories require all three limits to be set and positive.
    pub fn is_complete_for_autonomous(&self) -> bool {
        self.minutes_per_run.is_some_and(|v| v > 0)
            && self.runs_at_once.is_some_and(|v| v > 0)
            && self.runs_per_day.is_some_and(|v| v > 0)
    }
    /// Whether at least one run limit is configured.
    pub fn has_any(&self) -> bool {
        self.minutes_per_run.is_some()
            || self.runs_at_once.is_some()
            || self.runs_per_day.is_some()
    }


    /// Plain summary string for confirmation prompts and listings.
    pub fn summary(&self) -> String {
        let m = self
            .minutes_per_run
            .map(|v| format!("{v} min/run"))
            .unwrap_or_else(|| "no time limit".to_string());
        let c = self
            .runs_at_once
            .map(|v| format!("{v} at once"))
            .unwrap_or_else(|| "no concurrency limit".to_string());
        let d = self
            .runs_per_day
            .map(|v| format!("{v}/day"))
            .unwrap_or_else(|| "no daily limit".to_string());
        format!("{m}, {c}, {d}")
    }
}

/// Optional extra verification stages passed on to `wb` when supported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ExtraStages {
    #[serde(default)]
    pub critic: bool,
    #[serde(default)]
    pub reviewers: bool,
    #[serde(default)]
    pub negative_test: bool,
}

impl ExtraStages {
    pub fn any_enabled(&self) -> bool {
        self.critic || self.reviewers || self.negative_test
    }
}

/// Proof-checking stage configuration for a factory recipe.
///
/// Enforces `principle-prove-it-works`: binds command outputs, diff scope & test integrity,
/// optional runtime/browser artifacts, and independent fresh-context verification to the
/// candidate commit. Missing required evidence stays `unproven` (never faking green).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProofConfig {
    /// Enable the proof-checking stage (`--proof-verify`).
    /// Defaults to `false` when omitted from legacy recipes for backwards compatibility;
    /// use [`ProofConfig::standard()`] for new proof-checked presets (`enabled: true`).
    #[serde(default)]
    pub enabled: bool,
    /// Require captured runtime/artifact proof; if configured URLs are unreachable or none are
    /// configured, mark the proof status `unproven` (amber) rather than `verified`.
    #[serde(default)]
    pub require_artifacts: bool,
    /// Local loopback URLs to capture headless Chromium screenshot/console proof when CDP is reachable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub browser_urls: Vec<String>,
    /// Invoke independent fresh-context read-only proof verification (never the author session).
    #[serde(default)]
    pub fresh_verifier: bool,
    /// Additional paths that must not be modified without human approval (e.g. `.env`, `Cargo.lock`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected_paths: Vec<String>,
}

impl ProofConfig {
    /// Standard proof-checked preset (`enabled: true`, `fresh_verifier: true`).
    pub fn standard() -> Self {
        Self {
            enabled: true,
            require_artifacts: false,
            browser_urls: Vec::new(),
            fresh_verifier: true,
            protected_paths: Vec::new(),
        }
    }

    /// True when any proof-checking capability is configured on this recipe.
    pub fn is_active(&self) -> bool {
        self.enabled
            || self.require_artifacts
            || self.fresh_verifier
            || !self.browser_urls.is_empty()
            || !self.protected_paths.is_empty()
    }

    /// Helper for `skip_serializing_if` so legacy recipes without `[proof]` serialize identically.
    pub fn is_empty_default(&self) -> bool {
        !self.is_active()
    }
}

/// Complete code factory recipe stored in `<EVA_HOME>/factories/<name>/factory.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryRecipe {
    pub version: u32,
    pub name: String,
    pub folder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_file: Option<String>,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default = "default_worker")]
    pub worker: String,
    #[serde(default)]
    pub level: FactoryLevel,
    #[serde(default = "default_repair_passes")]
    pub repair_passes: u32,
    #[serde(default)]
    pub deliver: DeliverConfig,
    #[serde(default)]
    pub limits: LimitsConfig,
    #[serde(default)]
    pub plugins: Vec<String>,
    #[serde(default)]
    pub kits: Vec<String>,
    #[serde(default)]
    pub stages: ExtraStages,
    #[serde(default)]
    pub protected_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "ProofConfig::is_empty_default")]
    pub proof: ProofConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planner_model: Option<String>,
}

fn default_worker() -> String {
    "auto".to_string()
}

fn default_repair_passes() -> u32 {
    1
}

impl FactoryRecipe {
    /// Validate recipe schema version, name, checks, and internal invariants.
    pub fn validate(&self) -> Result<(), FactoryError> {
        if self.version > RECIPE_VERSION {
            return Err(FactoryError::new(format!(
                "Factory recipe '{}' uses version {}, which is newer than this program supports (version {}).",
                self.name, self.version, RECIPE_VERSION
            )));
        }
        if self.version == 0 {
            return Err(FactoryError::new(format!(
                "Factory recipe '{}' has invalid version 0.",
                self.name
            )));
        }
        validate_factory_name(&self.name)?;
        if self.folder.trim().is_empty() {
            return Err(FactoryError::new(
                "A factory recipe must specify a code folder.",
            ));
        }
        let non_empty_checks = self.checks.iter().filter(|c| !c.trim().is_empty()).count();
        if non_empty_checks == 0 {
            return Err(FactoryError::new(
                "A factory recipe must have at least one check command.",
            ));
        }
        if self.checks.iter().any(|c| c.trim().is_empty()) {
            return Err(FactoryError::new(
                "A factory recipe cannot contain an empty check command.",
            ));
        }
        if self.deliver.mode == DeliverMode::Merge && self.deliver.merge_target().is_none() {
            return Err(FactoryError::new(
                "Merge delivery requires a target branch name.",
            ));
        }
        if self.level == FactoryLevel::Autonomous && !self.limits.is_complete_for_autonomous() {
            return Err(FactoryError::new(
                "Autonomous factories require minutes_per_run, runs_at_once, and runs_per_day limits.",
            ));
        }
        for url in &self.proof.browser_urls {
            validate_loopback_proof_url(url)?;
        }
        if self
            .proof
            .protected_paths
            .iter()
            .any(|p| p.trim().is_empty())
        {
            return Err(FactoryError::new(
                "A factory recipe cannot contain an empty proof protected path.",
            ));
        }
        Ok(())
    }

    /// Parse a recipe TOML string, checking version before full schema errors when possible.
    pub fn from_toml_str(raw: &str) -> Result<Self, FactoryError> {
        // Peek version first so a newer format with unknown fields gives the clear version sentence.
        if let Ok(value) = toml::from_str::<toml::Value>(raw) {
            if let Some(ver) = value.get("version").and_then(|v| v.as_integer()) {
                if ver > RECIPE_VERSION as i64 {
                    return Err(FactoryError::new(format!(
                        "This factory recipe uses version {ver}, which is newer than this program supports (version {RECIPE_VERSION})."
                    )));
                }
            }
        }
        let mut recipe: FactoryRecipe = toml::from_str(raw)
            .map_err(|err| FactoryError::new(format!("Could not parse factory.toml: {err}.")))?;
        if recipe.protected_paths.is_empty() {
            recipe.protected_paths =
                default_protected_paths(&recipe.checks, recipe.rules_file.as_deref());
        }
        recipe.validate()?;
        Ok(recipe)
    }

    /// Serialize to canonical TOML after validating.
    pub fn to_toml_string(&self) -> Result<String, FactoryError> {
        self.validate()?;
        toml::to_string_pretty(self)
            .map_err(|err| FactoryError::new(format!("Could not serialize factory recipe: {err}.")))
    }

    /// Serialize to YAML after validating (pure Rust, preserves all recipe fields including `proof`).
    pub fn to_yaml_string(&self) -> Result<String, FactoryError> {
        self.validate()?;
        let mut out = String::new();
        out.push_str(&format!("version: {}\n", self.version));
        out.push_str(&format!("name: {}\n", yaml_quote(&self.name)));
        out.push_str(&format!("folder: {}\n", yaml_quote(&self.folder)));
        if let Some(rules) = &self.rules_file {
            out.push_str(&format!("rules_file: {}\n", yaml_quote(rules)));
        }
        write_yaml_str_list(&mut out, 0, "checks", &self.checks);
        out.push_str(&format!("worker: {}\n", yaml_quote(&self.worker)));
        out.push_str(&format!("level: {}\n", self.level.as_str()));
        out.push_str(&format!("repair_passes: {}\n", self.repair_passes));

        out.push_str("deliver:\n");
        let deliver_mode = match self.deliver.mode {
            DeliverMode::Branch => "branch",
            DeliverMode::Merge => "merge",
        };
        out.push_str(&format!("  mode: {deliver_mode}\n"));
        if let Some(target) = &self.deliver.target_branch {
            out.push_str(&format!("  target_branch: {}\n", yaml_quote(target)));
        }
        out.push_str(&format!("  merge_to_main: {}\n", self.deliver.merge_to_main));

        if self.limits.has_any() {
            out.push_str("limits:\n");
            if let Some(v) = self.limits.minutes_per_run {
                out.push_str(&format!("  minutes_per_run: {v}\n"));
            }
            if let Some(v) = self.limits.runs_at_once {
                out.push_str(&format!("  runs_at_once: {v}\n"));
            }
            if let Some(v) = self.limits.runs_per_day {
                out.push_str(&format!("  runs_per_day: {v}\n"));
            }
        }

        if !self.plugins.is_empty() {
            write_yaml_str_list(&mut out, 0, "plugins", &self.plugins);
        }
        if !self.kits.is_empty() {
            write_yaml_str_list(&mut out, 0, "kits", &self.kits);
        }

        if self.stages.any_enabled() {
            out.push_str("stages:\n");
            out.push_str(&format!("  critic: {}\n", self.stages.critic));
            out.push_str(&format!("  reviewers: {}\n", self.stages.reviewers));
            out.push_str(&format!("  negative_test: {}\n", self.stages.negative_test));
        }

        if !self.protected_paths.is_empty() {
            write_yaml_str_list(&mut out, 0, "protected_paths", &self.protected_paths);
        }

        if !self.proof.is_empty_default() {
            out.push_str("proof:\n");
            out.push_str(&format!("  enabled: {}\n", self.proof.enabled));
            out.push_str(&format!(
                "  require_artifacts: {}\n",
                self.proof.require_artifacts
            ));
            if !self.proof.browser_urls.is_empty() {
                write_yaml_str_list(&mut out, 2, "browser_urls", &self.proof.browser_urls);
            }
            out.push_str(&format!(
                "  fresh_verifier: {}\n",
                self.proof.fresh_verifier
            ));
            if !self.proof.protected_paths.is_empty() {
                write_yaml_str_list(&mut out, 2, "protected_paths", &self.proof.protected_paths);
            }
        }

        if let Some(notes) = &self.notes {
            out.push_str(&format!("notes: {}\n", yaml_quote(notes)));
        }

        Ok(out)
    }

    /// Parse a YAML factory recipe (backwards-compatible: omitted `proof` defaults to disabled).
    pub fn from_yaml_str(raw: &str) -> Result<Self, FactoryError> {
        let mut version = RECIPE_VERSION;
        let mut name = String::new();
        let mut folder = String::new();
        let mut rules_file: Option<String> = None;
        let mut checks: Vec<String> = Vec::new();
        let mut worker = default_worker();
        let mut level = FactoryLevel::default();
        let mut repair_passes = default_repair_passes();
        let mut deliver = DeliverConfig::default();
        let mut limits = LimitsConfig::default();
        let mut plugins: Vec<String> = Vec::new();
        let mut kits: Vec<String> = Vec::new();
        let mut stages = ExtraStages::default();
        let mut protected_paths: Vec<String> = Vec::new();
        let mut proof = ProofConfig::default();
        let mut notes: Option<String> = None;

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Section {
            Root,
            Deliver,
            Limits,
            Stages,
            Proof,
        }
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum ListTarget {
            Checks,
            Plugins,
            Kits,
            ProtectedPaths,
            ProofBrowserUrls,
            ProofProtectedPaths,
        }

        let mut section = Section::Root;
        let mut list_target: Option<(ListTarget, usize)> = None;

        for raw_line in raw.lines() {
            let line = raw_line.trim_end_matches('\r');
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();

            if let Some((target, parent_indent)) = list_target {
                if (indent > parent_indent || (indent == parent_indent && trimmed.starts_with('-')))
                    && (trimmed.starts_with("- ") || trimmed == "-")
                {
                    let item = parse_yaml_scalar(trimmed.strip_prefix('-').unwrap_or(""));
                    match target {
                        ListTarget::Checks => checks.push(item),
                        ListTarget::Plugins => plugins.push(item),
                        ListTarget::Kits => kits.push(item),
                        ListTarget::ProtectedPaths => protected_paths.push(item),
                        ListTarget::ProofBrowserUrls => proof.browser_urls.push(item),
                        ListTarget::ProofProtectedPaths => proof.protected_paths.push(item),
                    }
                    continue;
                }
                list_target = None;
            }

            if indent == 0 {
                section = Section::Root;
            }

            let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
                return Err(FactoryError::new(format!(
                    "Could not parse factory.yaml line: {trimmed}."
                )));
            };
            let key = k_raw.trim();
            let val = v_raw.trim();

            match section {
                Section::Root => match key {
                    "version" => {
                        let parsed = parse_yaml_scalar(val).parse::<u32>().map_err(|_| {
                            FactoryError::new(format!("Invalid version '{val}' in factory.yaml."))
                        })?;
                        if parsed > RECIPE_VERSION {
                            return Err(FactoryError::new(format!(
                                "This factory recipe uses version {parsed}, which is newer than this program supports (version {RECIPE_VERSION})."
                            )));
                        }
                        version = parsed;
                    }
                    "name" => name = parse_yaml_scalar(val),
                    "folder" => folder = parse_yaml_scalar(val),
                    "rules_file" => {
                        let s = parse_yaml_scalar(val);
                        if !s.is_empty() && s != "null" && s != "~" {
                            rules_file = Some(s);
                        }
                    }
                    "checks" => {
                        if val.is_empty() || val.starts_with('#') {
                            list_target = Some((ListTarget::Checks, indent));
                        } else if val.starts_with('[') && val.ends_with(']') {
                            checks.extend(parse_yaml_inline_list(val));
                        } else {
                            checks.push(parse_yaml_scalar(val));
                        }
                    }
                    "worker" => {
                        let s = parse_yaml_scalar(val);
                        if !s.is_empty() {
                            worker = s;
                        }
                    }
                    "level" => level = FactoryLevel::parse(&parse_yaml_scalar(val))?,
                    "repair_passes" => {
                        repair_passes = parse_yaml_scalar(val).parse::<u32>().map_err(|_| {
                            FactoryError::new(format!(
                                "Invalid repair_passes '{val}' in factory.yaml."
                            ))
                        })?;
                    }
                    "deliver" if val.is_empty() || val.starts_with('#') => {
                        section = Section::Deliver;
                    }
                    "limits" if val.is_empty() || val.starts_with('#') => {
                        section = Section::Limits;
                    }
                    "stages" if val.is_empty() || val.starts_with('#') => {
                        section = Section::Stages;
                    }
                    "proof" if val.is_empty() || val.starts_with('#') => {
                        section = Section::Proof;
                    }
                    "plugins" => {
                        if val.is_empty() || val.starts_with('#') {
                            list_target = Some((ListTarget::Plugins, indent));
                        } else if val.starts_with('[') && val.ends_with(']') {
                            plugins.extend(parse_yaml_inline_list(val));
                        }
                    }
                    "kits" => {
                        if val.is_empty() || val.starts_with('#') {
                            list_target = Some((ListTarget::Kits, indent));
                        } else if val.starts_with('[') && val.ends_with(']') {
                            kits.extend(parse_yaml_inline_list(val));
                        }
                    }
                    "protected_paths" => {
                        if val.is_empty() || val.starts_with('#') {
                            list_target = Some((ListTarget::ProtectedPaths, indent));
                        } else if val.starts_with('[') && val.ends_with(']') {
                            protected_paths.extend(parse_yaml_inline_list(val));
                        }
                    }
                    "notes" => {
                        let s = parse_yaml_scalar(val);
                        if !s.is_empty() && s != "null" && s != "~" {
                            notes = Some(s);
                        }
                    }
                    _ => {}
                },
                Section::Deliver => match key {
                    "mode" => {
                        deliver.mode = match parse_yaml_scalar(val).to_ascii_lowercase().as_str() {
                            "branch" => DeliverMode::Branch,
                            "merge" => DeliverMode::Merge,
                            other => {
                                return Err(FactoryError::new(format!(
                                    "Unknown deliver.mode '{other}' in factory.yaml."
                                )))
                            }
                        };
                    }
                    "target_branch" => {
                        let s = parse_yaml_scalar(val);
                        if !s.is_empty() && s != "null" && s != "~" {
                            deliver.target_branch = Some(s);
                        }
                    }
                    "merge_to_main" => deliver.merge_to_main = parse_yaml_bool(val, key)?,
                    _ => {}
                },
                Section::Limits => match key {
                    "minutes_per_run" => {
                        limits.minutes_per_run = Some(parse_yaml_u32(val, key)?);
                    }
                    "runs_at_once" => {
                        limits.runs_at_once = Some(parse_yaml_u32(val, key)?);
                    }
                    "runs_per_day" => {
                        limits.runs_per_day = Some(parse_yaml_u32(val, key)?);
                    }
                    _ => {}
                },
                Section::Stages => match key {
                    "critic" => stages.critic = parse_yaml_bool(val, key)?,
                    "reviewers" => stages.reviewers = parse_yaml_bool(val, key)?,
                    "negative_test" => stages.negative_test = parse_yaml_bool(val, key)?,
                    _ => {}
                },
                Section::Proof => match key {
                    "enabled" => proof.enabled = parse_yaml_bool(val, key)?,
                    "require_artifacts" => proof.require_artifacts = parse_yaml_bool(val, key)?,
                    "fresh_verifier" => proof.fresh_verifier = parse_yaml_bool(val, key)?,
                    "browser_urls" => {
                        if val.is_empty() || val.starts_with('#') {
                            list_target = Some((ListTarget::ProofBrowserUrls, indent));
                        } else if val.starts_with('[') && val.ends_with(']') {
                            proof.browser_urls.extend(parse_yaml_inline_list(val));
                        } else {
                            proof.browser_urls.push(parse_yaml_scalar(val));
                        }
                    }
                    "protected_paths" => {
                        if val.is_empty() || val.starts_with('#') {
                            list_target = Some((ListTarget::ProofProtectedPaths, indent));
                        } else if val.starts_with('[') && val.ends_with(']') {
                            proof.protected_paths.extend(parse_yaml_inline_list(val));
                        } else {
                            proof.protected_paths.push(parse_yaml_scalar(val));
                        }
                    }
                    _ => {}
                },
            }
        }

        if protected_paths.is_empty() {
            protected_paths = default_protected_paths(&checks, rules_file.as_deref());
        }

        let recipe = Self {
            version,
            name,
            folder,
            rules_file,
            checks,
            worker,
            level,
            repair_passes,
            deliver,
            limits,
            plugins,
            kits,
            stages,
            protected_paths,
            proof,
            notes,
            purpose: None,
            planner_model: None,
        };
        recipe.validate()?;
        Ok(recipe)
    }

    /// Extract the team-shareable subset written to `<folder>/.eva/factory.toml`.
    pub fn to_shared(&self) -> SharedFolderRecipe {
        SharedFolderRecipe {
            version: self.version,
            checks: self.checks.clone(),
            rules_file: self.rules_file.clone(),
            worker: self.worker.clone(),
            stages: self.stages.clone(),
            notes: self.notes.clone(),
        }
    }

    /// Apply only the team-shareable fields from a folder file, never touching level/deliver/limits.
    pub fn apply_shared(&mut self, shared: &SharedFolderRecipe) -> Result<(), FactoryError> {
        if shared.version > RECIPE_VERSION {
            return Err(FactoryError::new(format!(
                "The folder's .eva/factory.toml uses version {}, which is newer than this program supports (version {}).",
                shared.version, RECIPE_VERSION
            )));
        }
        let non_empty = shared.checks.iter().filter(|c| !c.trim().is_empty()).count();
        if non_empty == 0 {
            return Err(FactoryError::new(
                "The folder's .eva/factory.toml has no check commands and cannot be used.",
            ));
        }
        self.checks = shared.checks.clone();
        self.rules_file = shared.rules_file.clone();
        if !shared.worker.trim().is_empty() {
            self.worker = shared.worker.clone();
        }
        self.stages = shared.stages.clone();
        self.notes = shared.notes.clone();
        self.protected_paths = default_protected_paths(&self.checks, self.rules_file.as_deref());
        self.validate()
    }

    /// Single shell command joining all checks with `&&` so execution stops at the first failure.
    pub fn combined_verify_cmd(&self) -> String {
        self.checks
            .iter()
            .map(|c| c.trim())
            .collect::<Vec<_>>()
            .join(" && ")
    }

    /// Validate that merging into `target` is allowed given the folder's main branch name.
    pub fn check_main_branch_guard(&self, main_branch: Option<&str>) -> Result<(), FactoryError> {
        let Some(target) = self.deliver.merge_target() else {
            return Ok(());
        };
        let is_main = match main_branch {
            Some(main) => target == main,
            None => matches!(target, "main" | "master"),
        };
        if is_main && !self.deliver.merge_to_main {
            return Err(FactoryError::new(format!(
                "Merging into the main branch '{target}' is refused unless merge_to_main = true is set by its own confirmation."
            )));
        }
        Ok(())
    }
}

/// Team-shareable subset stored in `<folder>/.eva/factory.toml`.
///
/// Security invariant: `level`, `deliver`, `merge_to_main`, and `limits` are intentionally
/// absent from this struct and are never read from the code folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFolderRecipe {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules_file: Option<String>,
    #[serde(default = "default_worker")]
    pub worker: String,
    #[serde(default)]
    pub stages: ExtraStages,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

fn default_version() -> u32 {
    RECIPE_VERSION
}

/// Keys that must never be honored from `<folder>/.eva/factory.toml`.
pub const RESTRICTED_FOLDER_KEYS: &[&str] = &[
    "level",
    "deliver",
    "limits",
    "merge_into",
    "merge_to_main",
    "repair_passes",
    "protected_paths",
];

impl SharedFolderRecipe {
    /// Parse `<folder>/.eva/factory.toml`, returning the shareable subset and any ignored
    /// restricted keys found in the file.
    pub fn parse_and_detect_restricted(raw: &str) -> Result<(Self, Vec<String>), FactoryError> {
        let value: toml::Value = toml::from_str(raw).map_err(|err| {
            FactoryError::new(format!("Could not parse .eva/factory.toml: {err}."))
        })?;
        if let Some(ver) = value.get("version").and_then(|v| v.as_integer()) {
            if ver > RECIPE_VERSION as i64 {
                return Err(FactoryError::new(format!(
                    "The folder's .eva/factory.toml uses version {ver}, which is newer than this program supports (version {RECIPE_VERSION})."
                )));
            }
        }
        let mut ignored = Vec::new();
        if let Some(table) = value.as_table() {
            for &key in RESTRICTED_FOLDER_KEYS {
                if table.contains_key(key) {
                    ignored.push(key.to_string());
                }
            }
        }
        let shared: SharedFolderRecipe = toml::from_str(raw).map_err(|err| {
            FactoryError::new(format!("Could not parse .eva/factory.toml: {err}."))
        })?;
        Ok((shared, ignored))
    }

    pub fn to_toml_string(&self) -> Result<String, FactoryError> {
        toml::to_string_pretty(self).map_err(|err| {
            FactoryError::new(format!("Could not serialize .eva/factory.toml: {err}."))
        })
    }
}

/// Validate a factory name: non-empty, ASCII alphanumeric, `-`, `_`, no path separators.
pub fn validate_factory_name(name: &str) -> Result<(), FactoryError> {
    if name.is_empty() {
        return Err(FactoryError::new("Factory name cannot be empty."));
    }
    if name.len() > 64 {
        return Err(FactoryError::new(
            "Factory name must be 64 characters or fewer.",
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(FactoryError::new(format!(
            "Factory name '{name}' may only contain ASCII letters, digits, hyphens, and underscores."
        )));
    }
    Ok(())
}

/// Derive the default protected paths for a recipe:
/// files named by its check commands, CI files, the rules file, and `.eva/`.
pub fn default_protected_paths(checks: &[String], rules_file: Option<&str>) -> Vec<String> {
    let mut paths = BTreeSet::new();
    paths.insert(".eva/".to_string());
    paths.insert(".github/workflows/".to_string());
    paths.insert(".gitlab-ci.yml".to_string());
    paths.insert("gates/".to_string());

    if let Some(rules) = rules_file.map(str::trim).filter(|s| !s.is_empty()) {
        paths.insert(normalize_rel_path(rules));
    }

    for cmd in checks {
        for candidate in extract_paths_from_command(cmd) {
            paths.insert(candidate);
        }
    }

    paths.into_iter().collect()
}

fn validate_loopback_proof_url(raw: &str) -> Result<(), FactoryError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(FactoryError::new(
            "A factory recipe cannot contain an empty proof browser URL.",
        ));
    }
    let rest = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .ok_or_else(|| {
            FactoryError::new(format!(
                "Proof browser URL '{trimmed}' must start with http:// or https://."
            ))
        })?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
        return Err(FactoryError::new(format!(
            "Proof browser URL '{trimmed}' must target a local loopback address (127.0.0.1, localhost, or [::1])."
        )));
    }
    Ok(())
}

fn yaml_quote(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn write_yaml_str_list(out: &mut String, indent: usize, key: &str, items: &[String]) {
    let pad = " ".repeat(indent);
    if items.is_empty() {
        out.push_str(&format!("{pad}{key}: []\n"));
        return;
    }
    out.push_str(&format!("{pad}{key}:\n"));
    for item in items {
        out.push_str(&format!("{pad}  - {}\n", yaml_quote(item)));
    }
}

fn parse_yaml_scalar(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        let inner = &s[1..s.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2 {
        return s[1..s.len() - 1].replace("''", "'");
    }
    let without_comment = match s.find(" #") {
        Some(idx) => &s[..idx],
        None => s,
    };
    without_comment.trim().to_string()
}

fn parse_yaml_inline_list(raw: &str) -> Vec<String> {
    let inner = raw.trim().trim_start_matches('[').trim_end_matches(']').trim();
    if inner.is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            cur.push(ch);
            if q == '"' && ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            ',' => {
                items.push(parse_yaml_scalar(&cur));
                cur.clear();
            }
            other => cur.push(other),
        }
    }
    if !cur.trim().is_empty() {
        items.push(parse_yaml_scalar(&cur));
    }
    items
}

fn parse_yaml_bool(raw: &str, key: &str) -> Result<bool, FactoryError> {
    match parse_yaml_scalar(raw).to_ascii_lowercase().as_str() {
        "true" | "yes" => Ok(true),
        "false" | "no" => Ok(false),
        other => Err(FactoryError::new(format!(
            "Invalid boolean '{other}' for '{key}' in factory.yaml."
        ))),
    }
}

fn parse_yaml_u32(raw: &str, key: &str) -> Result<u32, FactoryError> {
    parse_yaml_scalar(raw).parse::<u32>().map_err(|_| {
        FactoryError::new(format!(
            "Invalid integer '{raw}' for '{key}' in factory.yaml."
        ))
    })
}

fn normalize_rel_path(raw: &str) -> String {
    raw.trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim_start_matches("./")
        .to_string()
}

fn extract_paths_from_command(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_tok in cmd.split_whitespace() {
        let tok = raw_tok
            .trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | '(' | ')' | ','));
        if tok.is_empty()
            || tok.starts_with('-')
            || matches!(tok, "&&" | "||" | "|" | ">" | ">>" | "<" | "2>&1")
            || tok.contains("://")
        {
            continue;
        }
        let cleaned = normalize_rel_path(tok);
        if cleaned.is_empty() || cleaned.starts_with('/') {
            continue;
        }
        let looks_like_file = cleaned.contains('/')
            || matches!(
                cleaned.as_str(),
                "Makefile" | "Justfile" | "Cargo.toml" | "package.json" | "pyproject.toml"
            )
            || cleaned.ends_with(".sh")
            || cleaned.ends_with(".py")
            || cleaned.ends_with(".rs")
            || cleaned.ends_with(".js")
            || cleaned.ends_with(".ts")
            || cleaned.ends_with(".toml")
            || cleaned.ends_with(".yml")
            || cleaned.ends_with(".yaml")
            || cleaned.ends_with(".json");
        if looks_like_file {
            out.push(cleaned);
        }
    }
    out
}

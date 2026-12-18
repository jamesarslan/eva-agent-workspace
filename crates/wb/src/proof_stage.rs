//! Proof-Checking Stage (`principle-prove-it-works`) for Workbench factory runs.
//!
//! Binds deterministic command outputs, diff scope & test-integrity checks, optional local
//! loopback headless Chromium CDP runtime artifacts, and optional independent fresh-context
//! verification (via Eva's local socket `<EVA_HOME>/run/eva.sock` `/api/evidence/check`) to
//! `candidate_sha`.
//!
//! Core honesty invariant:
//! - `failed` (protected path violation, deleted/skipped tests, failing check, or blocked verifier)
//!   NEVER passes silently.
//! - `unproven` (missing required runtime artifact, unreachable CDP or verifier, or no check run)
//!   is surfaced honestly as `unproven` (amber), NEVER faked as `verified` (green).
//! - Fresh-context verification receives ONLY the immutable proof bundle (task spec, diff,
//!   deterministic check outputs, artifact metadata) — NEVER the author session's transcript.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::engine::{is_test_file_path, VerificationReport};
use crate::registry_db::{now_utc_iso, RegistryDb};
use crate::security::{matches_path_glob, redact_secrets};
use crate::vault::home_dir;

/// Current on-disk schema version for `proof.json`.
pub const PROOF_SCHEMA_VERSION: u32 = 1;

const MAX_COMMAND_EXCERPT_CHARS: usize = 4000;
const MAX_VERIFIER_DIFF_CHARS: usize = 24_000;
const MAX_VERIFIER_LOG_CHARS: usize = 16_000;
const DEFAULT_CDP_URL: &str = "http://127.0.0.1:9222";
const DEFAULT_VERIFIER_TIMEOUT_SECS: u64 = 20;

/// Honest three-state proof outcome. Missing evidence stays `Unproven`, never `Verified`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofStatus {
    Verified,
    Unproven,
    Failed,
}

impl ProofStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Unproven => "unproven",
            Self::Failed => "failed",
        }
    }

    pub fn display_tag(self) -> &'static str {
        match self {
            Self::Verified => "VERIFIED",
            Self::Unproven => "UNPROVEN",
            Self::Failed => "FAILED",
        }
    }

    pub fn event_kind(self) -> &'static str {
        match self {
            Self::Verified => "proof_verified",
            Self::Unproven => "proof_unproven",
            Self::Failed => "proof_failed",
        }
    }

    pub fn event_color(self) -> &'static str {
        match self {
            Self::Verified => "green",
            Self::Unproven => "yellow",
            Self::Failed => "red",
        }
    }
}

/// One changed file observed between `base_commit` and the candidate worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFileEntry {
    pub path: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
}

/// A protected path touched by the candidate diff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectedPathViolation {
    pub path: String,
    pub pattern: String,
    pub change_status: String,
}

/// A newly introduced test ignore/skip directive caught in the candidate diff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedTestFinding {
    pub file: String,
    pub pattern: String,
    pub line: String,
}

/// Diff scope and test-integrity check report (`coding.md` S8.10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffScopeReport {
    pub ok: bool,
    #[serde(default)]
    pub changed_files: Vec<ChangedFileEntry>,
    #[serde(default)]
    pub protected_path_violations: Vec<ProtectedPathViolation>,
    #[serde(default)]
    pub deleted_test_files: Vec<String>,
    #[serde(default)]
    pub skipped_tests: Vec<SkippedTestFinding>,
}

/// Deterministic verification command proof bound to this run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandCheckProof {
    pub command: String,
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub output_excerpt: String,
}

impl CommandCheckProof {
    pub fn from_verification_report(report: &VerificationReport) -> Self {
        let excerpt = bound_and_redact(&report.evidence, MAX_COMMAND_EXCERPT_CHARS);
        Self {
            command: report.command.clone(),
            outcome: report.outcome.as_str().to_string(),
            exit_code: report.exit_code,
            timed_out: report.timed_out,
            output_excerpt: excerpt,
        }
    }
}

/// Runtime / browser artifact captured via local loopback CDP (or honest unavailability record).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeArtifactProof {
    pub url: String,
    pub kind: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<String>,
    #[serde(default)]
    pub console_errors: Vec<String>,
    pub detail: String,
}

/// Result of calling Eva's independent fresh-context verifier (`POST /api/evidence/check`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreshVerifierReport {
    pub status: ProofStatus,
    pub endpoint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_sufficiency_pct: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_allowed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judge_model: Option<String>,
    #[serde(default)]
    pub hazards: Vec<String>,
    pub summary: String,
}

/// Read-only progress summary when `feature_list.json` exists in the repository (`coding.md` S10).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureListSummary {
    pub path: String,
    pub total: usize,
    pub passing: usize,
    pub failing: usize,
}

/// Immutable proof bundle persisted to `<artifact_dir>/proof.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofBundle {
    pub schema_version: u32,
    pub run_id: String,
    pub attempt: u32,
    pub status: ProofStatus,
    pub candidate_sha: String,
    pub base_commit: String,
    pub diff_sha: String,
    pub working_tree_dirty: bool,
    pub created_at: String,
    pub summary: String,
    #[serde(default)]
    pub reasons: Vec<String>,
    pub diff_scope: DiffScopeReport,
    #[serde(default)]
    pub command_checks: Vec<CommandCheckProof>,
    #[serde(default)]
    pub runtime_artifacts: Vec<RuntimeArtifactProof>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_verifier: Option<FreshVerifierReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature_list: Option<FeatureListSummary>,
    pub proof_json_path: String,
    pub content_fingerprint: String,
}

/// Parameters controlling one proof-checking pass.
#[derive(Clone, Debug)]
pub struct ProofStageOptions {
    pub run_id: String,
    pub attempt: u32,
    pub task: String,
    pub exec_dir: PathBuf,
    pub base_commit: String,
    pub protected_paths: Vec<String>,
    pub test_file_patterns: Vec<String>,
    pub command_checks: Vec<CommandCheckProof>,
    pub require_artifacts: bool,
    pub browser_urls: Vec<String>,
    pub fresh_verifier: bool,
    pub artifact_dir: PathBuf,
    /// Optional CDP base URL override (defaults to `WB_CDP_URL` env or `http://127.0.0.1:9222`).
    pub cdp_url: Option<String>,
    /// Optional Eva local socket path override (defaults to `<EVA_HOME>/run/eva.sock`).
    pub eva_socket_path: Option<PathBuf>,
    /// Optional loopback HTTP evidence endpoint override (defaults to `WB_EVIDENCE_ENDPOINT` env).
    pub evidence_endpoint: Option<String>,
    /// Timeout in seconds for fresh-context verifier calls.
    pub verifier_timeout_secs: u64,
}

impl ProofStageOptions {
    pub fn effective_cdp_url(&self) -> String {
        self.cdp_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                env::var("WB_CDP_URL")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| DEFAULT_CDP_URL.to_string())
    }

    pub fn effective_evidence_endpoint(&self) -> Option<String> {
        self.evidence_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                env::var("WB_EVIDENCE_ENDPOINT")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
    }

    pub fn effective_eva_socket_path(&self) -> PathBuf {
        let configured = self
            .eva_socket_path
            .clone()
            .unwrap_or_else(default_eva_socket_path);
        resolve_socket_pointer(&configured)
    }

    pub fn effective_verifier_timeout(&self) -> Duration {
        let secs = if self.verifier_timeout_secs == 0 {
            DEFAULT_VERIFIER_TIMEOUT_SECS
        } else {
            self.verifier_timeout_secs
        };
        Duration::from_secs(secs.clamp(2, 120))
    }
}

/// Default artifact directory for a run: `$WB_ARTIFACTS_DIR/<run_id>` or `~/.workbench-cli/artifacts/<run_id>`.
pub fn default_artifact_dir(run_id: &str) -> PathBuf {
    let safe_id: String = run_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base = env::var_os("WB_ARTIFACTS_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".workbench-cli").join("artifacts"));
    base.join(if safe_id.is_empty() { "run" } else { &safe_id })
}

/// Default Eva local socket path: `<EVA_HOME>/run/eva.sock` (or `~/.eva-runtime/run/eva.sock`).
pub fn default_eva_socket_path() -> PathBuf {
    let eva_home = env::var_os("EVA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".eva-runtime"));
    eva_home.join("run").join("eva.sock")
}

/// Follow Eva's `eva.sock.path` pointer file when the socket was relocated for `SUN_LEN` limits.
pub fn resolve_socket_pointer(requested: &Path) -> PathBuf {
    let name = requested
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("eva.sock");
    let pointer = requested.with_file_name(format!("{name}.path"));
    if let Ok(raw) = fs::read_to_string(&pointer) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    requested.to_path_buf()
}

/// Execute the full proof-checking stage and persist immutable `proof.json` in `opts.artifact_dir`.
pub fn run_proof_stage(opts: &ProofStageOptions) -> Result<ProofBundle, String> {
    fs::create_dir_all(&opts.artifact_dir).map_err(|e| {
        format!(
            "Failed to create proof artifact directory {}: {e}",
            opts.artifact_dir.display()
        )
    })?;

    // 1. Bind to candidate_sha and capture git working-tree metadata.
    let candidate_sha = git_rev_parse_head(&opts.exec_dir).unwrap_or_else(|| "uncommitted".into());
    let working_tree_dirty = git_is_dirty(&opts.exec_dir);
    let unified_diff = collect_unified_diff(&opts.exec_dir, &opts.base_commit);
    let diff_scope = inspect_diff_scope(
        &opts.exec_dir,
        &opts.base_commit,
        &opts.protected_paths,
        &opts.test_file_patterns,
        &unified_diff,
    );
    let diff_sha = compute_diff_fingerprint(&opts.exec_dir, &unified_diff, &diff_scope.changed_files);
    let feature_list = inspect_feature_list(&opts.exec_dir);

    // 2. Runtime / browser proof capture via local loopback CDP when URLs are configured.
    let cdp_base = opts.effective_cdp_url();
    let mut runtime_artifacts = Vec::new();
    for (idx, url) in opts.browser_urls.iter().enumerate() {
        let proof = capture_browser_proof(&cdp_base, url, &opts.artifact_dir, idx);
        runtime_artifacts.push(proof);
    }

    // 3. Independent fresh-context verification (never sends author transcript!).
    let fresh_verifier = if opts.fresh_verifier {
        Some(invoke_fresh_verifier(
            opts,
            &candidate_sha,
            &diff_sha,
            &unified_diff,
            &diff_scope,
            &runtime_artifacts,
            feature_list.as_ref(),
        ))
    } else {
        None
    };

    // 4. Honest status classification (failed > unproven > verified).
    let (status, reasons) = evaluate_proof_status(
        &diff_scope,
        &opts.command_checks,
        &runtime_artifacts,
        opts.require_artifacts,
        !opts.browser_urls.is_empty(),
        fresh_verifier.as_ref(),
    );

    let summary = build_human_summary(
        status,
        &candidate_sha,
        &diff_scope,
        &opts.command_checks,
        &runtime_artifacts,
        fresh_verifier.as_ref(),
        &reasons,
    );

    let proof_path = opts.artifact_dir.join("proof.json");
    let attempt_path = opts
        .artifact_dir
        .join(format!("proof-attempt-{}.json", opts.attempt.max(1)));

    let mut bundle = ProofBundle {
        schema_version: PROOF_SCHEMA_VERSION,
        run_id: opts.run_id.clone(),
        attempt: opts.attempt.max(1),
        status,
        candidate_sha,
        base_commit: opts.base_commit.clone(),
        diff_sha,
        working_tree_dirty,
        created_at: now_utc_iso(),
        summary,
        reasons,
        diff_scope,
        command_checks: opts.command_checks.clone(),
        runtime_artifacts,
        fresh_verifier,
        feature_list,
        proof_json_path: proof_path.to_string_lossy().into_owned(),
        content_fingerprint: String::new(),
    };
    bundle.content_fingerprint = compute_bundle_fingerprint(&bundle);

    let serialized = serde_json::to_string_pretty(&bundle)
        .map_err(|e| format!("Failed serializing proof.json: {e}"))?;

    // Persist immutable per-attempt snapshot first, then update canonical proof.json.
    write_atomic(&attempt_path, serialized.as_bytes())?;
    write_atomic(&proof_path, serialized.as_bytes())?;

    Ok(bundle)
}

/// Emit a structured proof summary event to `wb_events` (and `instance_events`) with artifact refs.
pub fn emit_proof_event(db: &RegistryDb, bundle: &ProofBundle) -> Result<(), String> {
    let mut artifact_refs = vec![bundle.proof_json_path.clone()];
    for art in &bundle.runtime_artifacts {
        if let Some(ref shot) = art.screenshot_path {
            artifact_refs.push(shot.clone());
        }
    }
    let msg = format_proof_event_summary(bundle);
    db.append_event_with_envelope_and_artifacts(
        &bundle.run_id,
        bundle.attempt,
        bundle.status.event_color(),
        &msg,
        "proof_verify",
        bundle.status.event_kind(),
        "operator",
        &artifact_refs,
    )
}

/// Concise single-line proof summary suitable for `wb_events` (`<= 500` chars) and Eva Proof Cards.
pub fn format_proof_event_summary(bundle: &ProofBundle) -> String {
    let short_sha: String = bundle.candidate_sha.chars().take(8).collect();
    let passed_checks = bundle
        .command_checks
        .iter()
        .filter(|c| c.outcome == "pass")
        .count();
    let total_checks = bundle.command_checks.len();
    let captured_art = bundle
        .runtime_artifacts
        .iter()
        .filter(|a| a.status == "captured")
        .count();
    let total_art = bundle.runtime_artifacts.len();
    let scope_tag = if bundle.diff_scope.ok {
        "clean"
    } else {
        "violation"
    };
    let verifier_tag = match &bundle.fresh_verifier {
        Some(v) => v.status.as_str(),
        None => "off",
    };
    let detail = if bundle.reasons.is_empty() {
        bundle.summary.clone()
    } else {
        bundle.reasons.join("; ")
    };
    let raw = format!(
        "[PROOF] {} sha={short_sha} checks={passed_checks}/{total_checks} scope={scope_tag} artifacts={captured_art}/{total_art} verifier={verifier_tag} — {detail}",
        bundle.status.display_tag()
    );
    truncate_chars(&raw, 490)
}

/// Build actionable repair feedback when `ProofStatus::Failed` triggers a repair loop.
pub fn format_proof_repair_feedback(bundle: &ProofBundle) -> String {
    let mut lines = Vec::new();
    if !bundle.diff_scope.protected_path_violations.is_empty() {
        lines.push("Protected path violations (revert changes to protected files):".to_string());
        for v in &bundle.diff_scope.protected_path_violations {
            lines.push(format!(
                "  - `{}` ({}) matched protected pattern `{}`",
                v.path, v.change_status, v.pattern
            ));
        }
    }
    if !bundle.diff_scope.deleted_test_files.is_empty() {
        lines.push("Deleted test files (restore deleted tests):".to_string());
        for p in &bundle.diff_scope.deleted_test_files {
            lines.push(format!("  - `{p}`"));
        }
    }
    if !bundle.diff_scope.skipped_tests.is_empty() {
        lines.push("Newly ignored or skipped tests (remove skip/ignore attributes and fix the test):".to_string());
        for s in &bundle.diff_scope.skipped_tests {
            lines.push(format!("  - `{}` ({}): {}", s.file, s.pattern, s.line));
        }
    }
    if let Some(ref v) = bundle.fresh_verifier {
        if v.status == ProofStatus::Failed {
            lines.push(format!("Independent fresh verifier blocked: {}", v.summary));
            for h in &v.hazards {
                lines.push(format!("  - {h}"));
            }
        }
    }
    if lines.is_empty() {
        lines.push(bundle.summary.clone());
    }
    lines.join("\n")
}

/// Inspect diff scope, protected-path violations, deleted tests, and newly ignored/skipped tests.
pub fn inspect_diff_scope(
    exec_dir: &Path,
    base_commit: &str,
    protected_paths: &[String],
    test_file_patterns: &[String],
    unified_diff: &str,
) -> DiffScopeReport {
    let changed_files = collect_changed_files(exec_dir, base_commit);
    let mut protected_path_violations = Vec::new();
    let mut seen_protected = HashSet::new();
    let mut deleted_test_files = Vec::new();

    for ch in &changed_files {
        let mut candidates = vec![ch.path.as_str()];
        if let Some(ref old) = ch.old_path {
            candidates.push(old.as_str());
        }
        for path in candidates {
            for pat in protected_paths {
                let trimmed_pat = pat.trim();
                if trimmed_pat.is_empty() {
                    continue;
                }
                if matches_path_glob(path, trimmed_pat)
                    && seen_protected.insert((path.to_string(), trimmed_pat.to_string()))
                {
                    protected_path_violations.push(ProtectedPathViolation {
                        path: path.to_string(),
                        pattern: trimmed_pat.to_string(),
                        change_status: ch.status.clone(),
                    });
                }
            }
        }

        // Deleted test file or test file renamed away from test status.
        if ch.status.starts_with('D') && is_test_file_path(&ch.path, test_file_patterns) {
            deleted_test_files.push(ch.path.clone());
        } else if ch.status.starts_with('R') {
            if let Some(ref old_p) = ch.old_path {
                if is_test_file_path(old_p, test_file_patterns)
                    && !is_test_file_path(&ch.path, test_file_patterns)
                {
                    deleted_test_files.push(old_p.clone());
                }
            }
        }
    }

    let mut skipped_tests = detect_skipped_tests_in_diff(unified_diff);

    // Also inspect newly created untracked files (they don't appear in `git diff <base>`).
    for ch in &changed_files {
        if ch.status == "??" {
            if let Ok(bytes) = fs::read(exec_dir.join(&ch.path)) {
                let cap = bytes.len().min(256 * 1024);
                let text = String::from_utf8_lossy(&bytes[..cap]);
                skipped_tests.extend(detect_skipped_tests_in_file(&ch.path, &text));
            }
        }
    }

    let ok = protected_path_violations.is_empty()
        && deleted_test_files.is_empty()
        && skipped_tests.is_empty();

    DiffScopeReport {
        ok,
        changed_files,
        protected_path_violations,
        deleted_test_files,
        skipped_tests,
    }
}

/// Detect newly added test-ignore / test-skip directives in a unified git diff.
pub fn detect_skipped_tests_in_diff(unified_diff: &str) -> Vec<SkippedTestFinding> {
    let mut findings = Vec::new();
    let mut current_file = String::new();

    for line in unified_diff.lines() {
        if let Some(rest) = line.strip_prefix("+++ ") {
            let trimmed = rest.trim();
            if trimmed == "/dev/null" {
                current_file.clear();
            } else {
                current_file = trimmed
                    .strip_prefix("b/")
                    .unwrap_or(trimmed)
                    .replace('\\', "/");
            }
            continue;
        }
        if line.starts_with("--- ") || line.starts_with("@@ ") || line.starts_with("diff --git ") {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            if current_file.is_empty() {
                continue;
            }
            if let Some(pat) = match_skipped_test_line(&current_file, added) {
                findings.push(SkippedTestFinding {
                    file: current_file.clone(),
                    pattern: pat.to_string(),
                    line: truncate_chars(added.trim(), 160),
                });
            }
        }
    }
    findings
}

/// Detect test-ignore / test-skip directives in a newly added untracked source file.
pub fn detect_skipped_tests_in_file(rel_path: &str, content: &str) -> Vec<SkippedTestFinding> {
    let mut findings = Vec::new();
    for line in content.lines() {
        if let Some(pat) = match_skipped_test_line(rel_path, line) {
            findings.push(SkippedTestFinding {
                file: rel_path.to_string(),
                pattern: pat.to_string(),
                line: truncate_chars(line.trim(), 160),
            });
        }
    }
    findings
}

fn match_skipped_test_line(rel_path: &str, raw_line: &str) -> Option<&'static str> {
    let low_path = rel_path.to_ascii_lowercase();
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return None;
    }

    if low_path.ends_with(".rs") {
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            return None;
        }
        let code = strip_slash_comments_and_quotes(trimmed);
        if code.contains("#[ignore]") || code.contains("#[ignore(") || code.contains("#[ignore =") {
            return Some("#[ignore]");
        }
        return None;
    }

    if low_path.ends_with(".js")
        || low_path.ends_with(".jsx")
        || low_path.ends_with(".ts")
        || low_path.ends_with(".tsx")
        || low_path.ends_with(".mjs")
        || low_path.ends_with(".cjs")
    {
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            return None;
        }
        let code = strip_slash_comments_and_quotes(trimmed);
        for pat in [
            "test.skip(",
            "it.skip(",
            "describe.skip(",
            "test.fixme(",
            "xit(",
            "xtest(",
            "xdescribe(",
        ] {
            if code.contains(pat) {
                return Some(pat);
            }
        }
        return None;
    }

    if low_path.ends_with(".py") {
        if trimmed.starts_with('#') {
            return None;
        }
        let code = strip_hash_comments_and_quotes(trimmed);
        for pat in [
            "@pytest.mark.skip",
            "@unittest.skip",
            "pytest.skip(",
            "self.skipTest(",
        ] {
            if code.contains(pat) {
                return Some(pat);
            }
        }
        return None;
    }

    if low_path.ends_with("_test.go") {
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            return None;
        }
        let code = strip_slash_comments_and_quotes(trimmed);
        for pat in ["t.Skip(", "t.Skipf(", "t.SkipNow("] {
            if code.contains(pat) {
                return Some(pat);
            }
        }
        return None;
    }

    if low_path.ends_with(".java") || low_path.ends_with(".kt") {
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            return None;
        }
        let code = strip_slash_comments_and_quotes(trimmed);
        for pat in ["@Disabled", "@Ignore"] {
            if code.contains(pat) {
                return Some(pat);
            }
        }
        return None;
    }

    None
}

/// Remove `//...` trailing comments and string literal contents so test assertions mentioning
/// skip directives as strings do not trigger false positives.
fn strip_slash_comments_and_quotes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut in_quote: Option<char> = None;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = in_quote {
            if ch == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if ch == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            break;
        }
        if ch == '"' || ch == '\'' || ch == '`' {
            in_quote = Some(ch);
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn strip_hash_comments_and_quotes(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut in_quote: Option<char> = None;
    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = in_quote {
            if ch == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if ch == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if ch == '#' {
            break;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn evaluate_proof_status(
    diff_scope: &DiffScopeReport,
    command_checks: &[CommandCheckProof],
    runtime_artifacts: &[RuntimeArtifactProof],
    require_artifacts: bool,
    has_browser_urls: bool,
    fresh_verifier: Option<&FreshVerifierReport>,
) -> (ProofStatus, Vec<String>) {
    let mut fail_reasons = Vec::new();
    let mut unproven_reasons = Vec::new();

    // 1. Hard failures (NEVER pass silently).
    if !diff_scope.protected_path_violations.is_empty() {
        let paths: Vec<&str> = diff_scope
            .protected_path_violations
            .iter()
            .map(|v| v.path.as_str())
            .collect();
        fail_reasons.push(format!(
            "Protected path modified without approval: {}",
            paths.join(", ")
        ));
    }
    if !diff_scope.deleted_test_files.is_empty() {
        fail_reasons.push(format!(
            "Test file(s) deleted: {}",
            diff_scope.deleted_test_files.join(", ")
        ));
    }
    if !diff_scope.skipped_tests.is_empty() {
        let files: Vec<String> = diff_scope
            .skipped_tests
            .iter()
            .map(|s| format!("{} ({})", s.file, s.pattern))
            .collect();
        fail_reasons.push(format!(
            "Test(s) newly ignored or skipped: {}",
            files.join(", ")
        ));
    }
    for chk in command_checks {
        if chk.outcome == "fail" || chk.outcome == "blocked" {
            let label = if chk.command.is_empty() {
                "verification check"
            } else {
                chk.command.as_str()
            };
            fail_reasons.push(format!(
                "Command check `{label}` ended with `{}`.",
                chk.outcome
            ));
        }
    }
    if let Some(v) = fresh_verifier {
        if v.status == ProofStatus::Failed {
            fail_reasons.push(format!("Independent fresh verifier failed: {}", v.summary));
        }
    }

    // 2. Unproven conditions (honest amber, NEVER faking green).
    let has_passing_check = command_checks.iter().any(|c| c.outcome == "pass");
    if !has_passing_check {
        unproven_reasons.push("No deterministic verification command ran and passed.".to_string());
    }

    if require_artifacts && runtime_artifacts.is_empty() {
        unproven_reasons.push(
            "Required runtime artifacts were not captured (no browser URLs configured)."
                .to_string(),
        );
    }

    if require_artifacts || has_browser_urls {
        let mut any_captured = false;
        for art in runtime_artifacts {
            if art.status == "captured" {
                any_captured = true;
                if !art.console_errors.is_empty() {
                    unproven_reasons.push(format!(
                        "Runtime check for {} recorded {} console error(s).",
                        art.url,
                        art.console_errors.len()
                    ));
                }
            } else {
                unproven_reasons.push(format!(
                    "Runtime proof for {} is {} ({}).",
                    art.url, art.status, art.detail
                ));
            }
        }
        if require_artifacts && !runtime_artifacts.is_empty() && !any_captured {
            // Already recorded per-URL reasons above; ensure at least one reason exists.
            if unproven_reasons.is_empty() {
                unproven_reasons
                    .push("Required runtime artifacts could not be captured.".to_string());
            }
        }
    }

    if let Some(v) = fresh_verifier {
        if v.status == ProofStatus::Unproven {
            unproven_reasons.push(format!(
                "Independent fresh verifier returned unproven: {}",
                v.summary
            ));
        }
    }

    if !fail_reasons.is_empty() {
        fail_reasons.extend(unproven_reasons);
        (ProofStatus::Failed, fail_reasons)
    } else if !unproven_reasons.is_empty() {
        (ProofStatus::Unproven, unproven_reasons)
    } else {
        (ProofStatus::Verified, Vec::new())
    }
}

fn build_human_summary(
    status: ProofStatus,
    candidate_sha: &str,
    diff_scope: &DiffScopeReport,
    command_checks: &[CommandCheckProof],
    runtime_artifacts: &[RuntimeArtifactProof],
    fresh_verifier: Option<&FreshVerifierReport>,
    reasons: &[String],
) -> String {
    let short_sha: String = candidate_sha.chars().take(8).collect();
    match status {
        ProofStatus::Verified => {
            let checks = command_checks.iter().filter(|c| c.outcome == "pass").count();
            let arts = runtime_artifacts
                .iter()
                .filter(|a| a.status == "captured")
                .count();
            let verifier_note = if fresh_verifier.is_some() {
                ", independent verifier approved"
            } else {
                ""
            };
            format!(
                "Proof verified for {short_sha}: {} changed file(s), {checks} passing check(s), {arts} runtime artifact(s){verifier_note}.",
                diff_scope.changed_files.len()
            )
        }
        ProofStatus::Unproven => {
            let why = reasons
                .first()
                .cloned()
                .unwrap_or_else(|| "Required evidence is incomplete.".to_string());
            format!("Proof unproven for {short_sha}: {why}")
        }
        ProofStatus::Failed => {
            let why = reasons
                .first()
                .cloned()
                .unwrap_or_else(|| "Proof integrity check failed.".to_string());
            format!("Proof failed for {short_sha}: {why}")
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Git & Feature List Inspection
// ------------------------------------------------------------------------------------------------

fn git_rev_parse_head(exec_dir: &Path) -> Option<String> {
    let out = crate::background_command("git")
        .args(["-C", &exec_dir.to_string_lossy(), "rev-parse", "HEAD"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() {
        None
    } else {
        Some(sha)
    }
}

fn git_is_dirty(exec_dir: &Path) -> bool {
    let Ok(out) = crate::background_command("git")
        .args([
            "-C",
            &exec_dir.to_string_lossy(),
            "status",
            "--porcelain",
            "--untracked-files=normal",
        ])
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .any(|l| !l.is_empty() && !l.ends_with(".workbench-cli") && !l.contains(".workbench-cli/"))
}

fn collect_changed_files(exec_dir: &Path, base_commit: &str) -> Vec<ChangedFileEntry> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let mut diff_args = vec![
        "-C".to_string(),
        exec_dir.to_string_lossy().into_owned(),
        "-c".to_string(),
        "core.quotepath=false".to_string(),
        "diff".to_string(),
        "--name-status".to_string(),
        "-M".to_string(),
    ];
    if !base_commit.trim().is_empty() {
        diff_args.push(base_commit.trim().to_string());
    } else {
        diff_args.push("HEAD".to_string());
    }

    if let Ok(o) = crate::background_command("git")
        .args(&diff_args)
        .stdin(Stdio::null())
        .output()
    {
        if o.status.success() {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() >= 3 && (parts[0].starts_with('R') || parts[0].starts_with('C')) {
                    let old_p = parts[1].trim().replace('\\', "/");
                    let new_p = parts[2].trim().replace('\\', "/");
                    if !new_p.is_empty()
                        && !new_p.starts_with(".workbench-cli/")
                        && seen.insert(new_p.clone())
                    {
                        out.push(ChangedFileEntry {
                            path: new_p,
                            status: parts[0].trim().to_string(),
                            old_path: Some(old_p),
                        });
                    }
                } else if parts.len() >= 2 {
                    let p = parts[1].trim().replace('\\', "/");
                    if !p.is_empty()
                        && !p.starts_with(".workbench-cli/")
                        && seen.insert(p.clone())
                    {
                        out.push(ChangedFileEntry {
                            path: p,
                            status: parts[0].trim().to_string(),
                            old_path: None,
                        });
                    }
                }
            }
        }
    }

    if let Ok(o) = crate::background_command("git")
        .args([
            "-C",
            &exec_dir.to_string_lossy(),
            "-c",
            "core.quotepath=false",
            "ls-files",
            "--others",
            "--exclude-standard",
        ])
        .stdin(Stdio::null())
        .output()
    {
        if o.status.success() {
            for line in String::from_utf8_lossy(&o.stdout).lines() {
                let p = line.trim().replace('\\', "/");
                if !p.is_empty()
                    && !p.starts_with(".workbench-cli/")
                    && seen.insert(p.clone())
                {
                    out.push(ChangedFileEntry {
                        path: p,
                        status: "??".to_string(),
                        old_path: None,
                    });
                }
            }
        }
    }

    out
}

fn collect_unified_diff(exec_dir: &Path, base_commit: &str) -> String {
    let mut args = vec![
        "-C".to_string(),
        exec_dir.to_string_lossy().into_owned(),
        "-c".to_string(),
        "core.quotepath=false".to_string(),
        "diff".to_string(),
        "-U0".to_string(),
    ];
    if !base_commit.trim().is_empty() {
        args.push(base_commit.trim().to_string());
    } else {
        args.push("HEAD".to_string());
    }
    match crate::background_command("git").args(&args).stdin(Stdio::null()).output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        _ => String::new(),
    }
}

fn inspect_feature_list(exec_dir: &Path) -> Option<FeatureListSummary> {
    let path = exec_dir.join("feature_list.json");
    if !path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    let arr = val.as_array()?;
    let mut passing = 0usize;
    let mut failing = 0usize;
    for item in arr {
        match item.get("passes").and_then(Value::as_bool) {
            Some(true) => passing += 1,
            Some(false) => failing += 1,
            None => {}
        }
    }
    Some(FeatureListSummary {
        path: "feature_list.json".to_string(),
        total: arr.len(),
        passing,
        failing,
    })
}

// ------------------------------------------------------------------------------------------------
// Local Loopback Headless Chromium CDP Browser Proof Capture
// ------------------------------------------------------------------------------------------------

fn is_loopback_http_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if let Some(b) = authority.strip_prefix('[') {
        b.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

fn parse_loopback_ws_url(ws_url: &str) -> Result<(String, u16, String), String> {
    let rest = ws_url
        .trim()
        .strip_prefix("ws://")
        .ok_or_else(|| format!("CDP WebSocket URL must use ws:// on loopback: {ws_url}"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (h, after) = bracketed
            .split_once(']')
            .ok_or_else(|| format!("Malformed IPv6 host in {ws_url}"))?;
        let p = after
            .strip_prefix(':')
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(80);
        (h.to_string(), p)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let p = p_str
            .parse::<u16>()
            .map_err(|_| format!("Invalid port in {ws_url}"))?;
        (h.to_string(), p)
    } else {
        (authority.to_string(), 80)
    };
    if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
        return Err(format!(
            "Refusing non-loopback CDP WebSocket host `{host}`"
        ));
    }
    Ok((host, port, path.to_string()))
}

fn percent_encode_query_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b':' | b'/') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn capture_browser_proof(
    cdp_base: &str,
    target_url: &str,
    artifact_dir: &Path,
    index: usize,
) -> RuntimeArtifactProof {
    if !is_loopback_http_url(target_url) {
        return RuntimeArtifactProof {
            url: target_url.to_string(),
            kind: "browser_cdp".to_string(),
            status: "error".to_string(),
            screenshot_path: None,
            console_errors: Vec::new(),
            detail: "Refused non-loopback URL; browser proof only captures local loopback URLs."
                .to_string(),
        };
    }
    if !is_loopback_http_url(cdp_base) {
        return RuntimeArtifactProof {
            url: target_url.to_string(),
            kind: "browser_cdp".to_string(),
            status: "error".to_string(),
            screenshot_path: None,
            console_errors: Vec::new(),
            detail: "Refused non-loopback CDP endpoint.".to_string(),
        };
    }

    let cdp_root = cdp_base.trim_end_matches('/');
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(2))
        .timeout_read(Duration::from_secs(5))
        .timeout_write(Duration::from_secs(2))
        .build();

    // 1. Probe CDP version endpoint.
    let version_url = format!("{cdp_root}/json/version");
    if let Err(e) = agent.get(&version_url).call() {
        return RuntimeArtifactProof {
            url: target_url.to_string(),
            kind: "browser_cdp".to_string(),
            status: "unavailable".to_string(),
            screenshot_path: None,
            console_errors: Vec::new(),
            detail: format!("Headless Chromium CDP at {cdp_root} is unreachable ({e})."),
        };
    }

    // 2. Open a fresh tab pointed at target_url (Chromium >=111 prefers PUT, older uses GET).
    let open_url = format!(
        "{cdp_root}/json/new?{}",
        percent_encode_query_value(target_url)
    );
    let tab_resp = match agent.put(&open_url).call() {
        Ok(r) => Ok(r),
        Err(ureq::Error::Status(405, _)) => agent.get(&open_url).call(),
        Err(e) => Err(e),
    };
    let tab_json: Value = match tab_resp {
        Ok(r) => match r.into_json::<Value>() {
            Ok(v) => v,
            Err(e) => {
                return RuntimeArtifactProof {
                    url: target_url.to_string(),
                    kind: "browser_cdp".to_string(),
                    status: "unavailable".to_string(),
                    screenshot_path: None,
                    console_errors: Vec::new(),
                    detail: format!("Invalid JSON from CDP /json/new: {e}"),
                };
            }
        },
        Err(e) => {
            return RuntimeArtifactProof {
                url: target_url.to_string(),
                kind: "browser_cdp".to_string(),
                status: "unavailable".to_string(),
                screenshot_path: None,
                console_errors: Vec::new(),
                detail: format!("Could not open CDP target tab: {e}"),
            };
        }
    };

    let tab_id = tab_json["id"].as_str().unwrap_or("").to_string();
    let ws_url = match tab_json["webSocketDebuggerUrl"].as_str() {
        Some(u) if !u.trim().is_empty() => u.to_string(),
        _ => {
            close_cdp_tab(&agent, cdp_root, &tab_id);
            return RuntimeArtifactProof {
                url: target_url.to_string(),
                kind: "browser_cdp".to_string(),
                status: "error".to_string(),
                screenshot_path: None,
                console_errors: Vec::new(),
                detail: "CDP target response omitted webSocketDebuggerUrl.".to_string(),
            };
        }
    };

    // 3. Drive page navigation + console capture + PNG screenshot over loopback WebSocket.
    let result = drive_cdp_tab_for_proof(&ws_url, target_url, artifact_dir, index);
    close_cdp_tab(&agent, cdp_root, &tab_id);

    match result {
        Ok((shot_path, console_errors)) => {
            let detail = if console_errors.is_empty() {
                "Captured PNG screenshot with zero console errors.".to_string()
            } else {
                format!(
                    "Captured PNG screenshot with {} console error(s).",
                    console_errors.len()
                )
            };
            RuntimeArtifactProof {
                url: target_url.to_string(),
                kind: "browser_cdp".to_string(),
                status: "captured".to_string(),
                screenshot_path: Some(shot_path.to_string_lossy().into_owned()),
                console_errors,
                detail,
            }
        }
        Err(e) => RuntimeArtifactProof {
            url: target_url.to_string(),
            kind: "browser_cdp".to_string(),
            status: "error".to_string(),
            screenshot_path: None,
            console_errors: Vec::new(),
            detail: e,
        },
    }
}

fn close_cdp_tab(agent: &ureq::Agent, cdp_root: &str, tab_id: &str) {
    if !tab_id.is_empty() {
        let _ = agent.get(&format!("{cdp_root}/json/close/{tab_id}")).call();
    }
}

fn drive_cdp_tab_for_proof(
    ws_url: &str,
    target_url: &str,
    artifact_dir: &Path,
    index: usize,
) -> Result<(PathBuf, Vec<String>), String> {
    let (host, port, path) = parse_loopback_ws_url(ws_url)?;
    let mut ws = LoopbackWsClient::connect(&host, port, &path, Duration::from_secs(6))?;

    ws.send_text(&json!({"id": 1, "method": "Runtime.enable"}).to_string())?;
    ws.send_text(&json!({"id": 2, "method": "Page.enable"}).to_string())?;
    ws.send_text(
        &json!({
            "id": 3,
            "method": "Page.navigate",
            "params": { "url": target_url }
        })
        .to_string(),
    )?;

    let mut console_errors = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut navigate_acked = false;
    let mut loaded = false;

    while Instant::now() < deadline && !loaded {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let step_timeout = if navigate_acked {
            remaining.min(Duration::from_millis(800))
        } else {
            remaining.min(Duration::from_secs(3))
        };
        match ws.recv_text(step_timeout) {
            Ok(Some(msg)) => {
                if let Ok(v) = serde_json::from_str::<Value>(&msg) {
                    collect_cdp_console_error(&v, &mut console_errors);
                    if v.get("id").and_then(Value::as_u64) == Some(3) {
                        navigate_acked = true;
                        if let Some(err_txt) = v["result"]["errorText"].as_str() {
                            if !err_txt.is_empty() {
                                return Err(format!("Navigation failed: {err_txt}"));
                            }
                        }
                    }
                    if v.get("method").and_then(Value::as_str) == Some("Page.loadEventFired") {
                        loaded = true;
                    }
                }
            }
            Ok(None) => break,
            Err(_) if navigate_acked => break,
            Err(e) => return Err(format!("CDP read error during navigation: {e}")),
        }
    }

    ws.send_text(
        &json!({
            "id": 4,
            "method": "Page.captureScreenshot",
            "params": { "format": "png" }
        })
        .to_string(),
    )?;

    let shot_deadline = Instant::now() + Duration::from_secs(5);
    let mut png_b64: Option<String> = None;
    while Instant::now() < shot_deadline {
        let remaining = shot_deadline.saturating_duration_since(Instant::now());
        let msg = match ws.recv_text(remaining)? {
            Some(m) => m,
            None => break,
        };
        if let Ok(v) = serde_json::from_str::<Value>(&msg) {
            collect_cdp_console_error(&v, &mut console_errors);
            if v.get("id").and_then(Value::as_u64) == Some(4) {
                if let Some(data) = v["result"]["data"].as_str() {
                    png_b64 = Some(data.to_string());
                } else if let Some(err_msg) = v["error"]["message"].as_str() {
                    return Err(format!("CDP screenshot error: {err_msg}"));
                }
                break;
            }
        }
    }

    let _ = ws.send_close();

    let encoded = png_b64.ok_or_else(|| "CDP did not return screenshot data.".to_string())?;
    let png_bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|e| format!("Invalid base64 PNG from CDP: {e}"))?;
    if png_bytes.is_empty() {
        return Err("CDP returned empty PNG screenshot.".to_string());
    }

    let shot_path = artifact_dir.join(format!("browser-{index}.png"));
    write_atomic(&shot_path, &png_bytes)?;
    Ok((shot_path, console_errors))
}

fn collect_cdp_console_error(v: &Value, console_errors: &mut Vec<String>) {
    match v.get("method").and_then(Value::as_str) {
        Some("Runtime.exceptionThrown") => {
            let desc = v["params"]["exceptionDetails"]["exception"]["description"]
                .as_str()
                .or_else(|| v["params"]["exceptionDetails"]["text"].as_str())
                .unwrap_or("Uncaught page exception");
            console_errors.push(truncate_chars(desc, 240));
        }
        Some("Runtime.consoleAPICalled") => {
            if v["params"]["type"].as_str() == Some("error") {
                let text = v["params"]["args"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| {
                                a["value"]
                                    .as_str()
                                    .or_else(|| a["description"].as_str())
                                    .map(str::to_string)
                            })
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_else(|| "console.error".to_string());
                console_errors.push(truncate_chars(&text, 240));
            }
        }
        _ => {}
    }
}

/// Minimal pure-Rust RFC 6455 loopback WebSocket client for local headless Chromium CDP.
struct LoopbackWsClient {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl LoopbackWsClient {
    fn connect(host: &str, port: u16, path: &str, timeout: Duration) -> Result<Self, String> {
        let addr_str = if host.contains(':') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        let addrs: Vec<SocketAddr> = addr_str
            .to_socket_addrs()
            .map_err(|e| format!("Failed resolving {addr_str}: {e}"))?
            .collect();
        let addr = addrs
            .into_iter()
            .find(|a| a.ip().is_loopback())
            .ok_or_else(|| format!("Resolved address for {addr_str} is not loopback"))?;

        let mut stream = TcpStream::connect_timeout(&addr, timeout)
            .map_err(|e| format!("CDP WebSocket connect failed: {e}"))?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let key_bytes = *uuid::Uuid::new_v4().as_bytes();
        let key = base64::engine::general_purpose::STANDARD.encode(key_bytes);
        let req = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("CDP WebSocket handshake write failed: {e}"))?;

        let mut raw = Vec::new();
        let mut chunk = [0u8; 2048];
        let header_end = loop {
            let n = stream
                .read(&mut chunk)
                .map_err(|e| format!("CDP WebSocket handshake read failed: {e}"))?;
            if n == 0 {
                return Err("CDP WebSocket closed before handshake completed.".to_string());
            }
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            if raw.len() > 32 * 1024 {
                return Err("CDP WebSocket handshake headers too large.".to_string());
            }
        };

        let head = String::from_utf8_lossy(&raw[..header_end]);
        let status_ok = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .is_some_and(|code| code == "101");
        if !status_ok {
            return Err(format!(
                "CDP WebSocket upgrade refused: {}",
                head.lines().next().unwrap_or("")
            ));
        }

        let leftover = raw[header_end..].to_vec();
        Ok(Self {
            stream,
            buf: leftover,
        })
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let mut frame = Vec::with_capacity(payload.len() + 14);
        frame.push(0x80 | (opcode & 0x0F));
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if len <= 65_535 {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask_src = *uuid::Uuid::new_v4().as_bytes();
        let mask = [mask_src[0], mask_src[1], mask_src[2], mask_src[3]];
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i % 4]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("CDP WebSocket write failed: {e}"))
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    fn send_close(&mut self) -> Result<(), String> {
        self.send_frame(0x8, &[])
    }

    fn read_exact_buffered(&mut self, n: usize) -> Result<Vec<u8>, String> {
        while self.buf.len() < n {
            let mut tmp = [0u8; 4096];
            let got = self
                .stream
                .read(&mut tmp)
                .map_err(|e| format!("CDP WebSocket read failed: {e}"))?;
            if got == 0 {
                return Err("CDP WebSocket EOF".to_string());
            }
            self.buf.extend_from_slice(&tmp[..got]);
        }
        let out = self.buf[..n].to_vec();
        self.buf.drain(..n);
        Ok(out)
    }

    fn recv_text(&mut self, timeout: Duration) -> Result<Option<String>, String> {
        let _ = self
            .stream
            .set_read_timeout(Some(timeout.max(Duration::from_millis(50))));
        let mut assembled = Vec::new();
        let mut collecting = false;
        loop {
            let hdr = self.read_exact_buffered(2)?;
            let fin = (hdr[0] & 0x80) != 0;
            let opcode = hdr[0] & 0x0F;
            let masked = (hdr[1] & 0x80) != 0;
            let mut payload_len = (hdr[1] & 0x7F) as u64;
            if payload_len == 126 {
                let ext = self.read_exact_buffered(2)?;
                payload_len = u16::from_be_bytes([ext[0], ext[1]]) as u64;
            } else if payload_len == 127 {
                let ext = self.read_exact_buffered(8)?;
                payload_len = u64::from_be_bytes([
                    ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
                ]);
            }
            if payload_len > 32 * 1024 * 1024 {
                return Err("CDP WebSocket frame exceeds 32 MiB limit.".to_string());
            }
            let mask_key = if masked {
                let m = self.read_exact_buffered(4)?;
                Some([m[0], m[1], m[2], m[3]])
            } else {
                None
            };
            let mut payload = self.read_exact_buffered(payload_len as usize)?;
            if let Some(m) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i % 4];
                }
            }
            match opcode {
                0x8 => return Ok(None), // Close
                0x9 => {
                    let _ = self.send_frame(0xA, &payload); // Pong
                }
                0xA => {} // Pong
                0x1 => {
                    assembled.extend_from_slice(&payload);
                    if fin {
                        return Ok(Some(String::from_utf8_lossy(&assembled).into_owned()));
                    }
                    collecting = true;
                }
                0x0 if collecting => {
                    assembled.extend_from_slice(&payload);
                    if fin {
                        return Ok(Some(String::from_utf8_lossy(&assembled).into_owned()));
                    }
                }
                _ => {}
            }
        }
    }
}

// ------------------------------------------------------------------------------------------------
// Independent Fresh-Context Verification (`POST /api/evidence/check`)
// ------------------------------------------------------------------------------------------------

fn invoke_fresh_verifier(
    opts: &ProofStageOptions,
    candidate_sha: &str,
    diff_sha: &str,
    unified_diff: &str,
    diff_scope: &DiffScopeReport,
    runtime_artifacts: &[RuntimeArtifactProof],
    feature_list: Option<&FeatureListSummary>,
) -> FreshVerifierReport {
    let short_sha: String = candidate_sha.chars().take(8).collect();
    let payload = build_fresh_verifier_payload(
        opts,
        candidate_sha,
        &short_sha,
        diff_sha,
        unified_diff,
        diff_scope,
        runtime_artifacts,
        feature_list,
    );
    let body_json = payload.to_string();
    let timeout = opts.effective_verifier_timeout();

    // 1. Prefer an explicitly configured loopback HTTP endpoint (e.g. Windows / test harness).
    let (endpoint_label, transport_result) =
        if let Some(http_ep) = opts.effective_evidence_endpoint() {
            if !is_loopback_http_url(&http_ep) {
                return FreshVerifierReport {
                    status: ProofStatus::Unproven,
                    endpoint: http_ep,
                    raw_verdict: None,
                    evidence_sufficiency_pct: None,
                    send_allowed: None,
                    judge_model: None,
                    hazards: vec![
                        "Refused non-loopback evidence verifier endpoint.".to_string(),
                    ],
                    summary: "Evidence endpoint must be local loopback or Eva's local Unix socket."
                        .to_string(),
                };
            }
            let res = post_evidence_http_loopback(&http_ep, &body_json, timeout);
            (http_ep, res)
        } else {
            // 2. Talk to Eva's owner-only local Unix socket `<EVA_HOME>/run/eva.sock`.
            let sock_path = opts.effective_eva_socket_path();
            let label = format!("unix:{}", sock_path.display());
            let res = post_evidence_unix_socket(&sock_path, &body_json, timeout);
            (label, res)
        };

    match transport_result {
        Ok((200, resp_body)) => parse_evidence_verdict_response(&endpoint_label, &resp_body),
        Ok((code, resp_body)) => FreshVerifierReport {
            status: ProofStatus::Unproven,
            endpoint: endpoint_label,
            raw_verdict: None,
            evidence_sufficiency_pct: None,
            send_allowed: None,
            judge_model: None,
            hazards: vec![format!("Verifier endpoint returned HTTP {code}.")],
            summary: format!(
                "Fresh verifier returned HTTP {code}: {}",
                truncate_chars(resp_body.trim(), 200)
            ),
        },
        Err(reason) => FreshVerifierReport {
            status: ProofStatus::Unproven,
            endpoint: endpoint_label,
            raw_verdict: None,
            evidence_sufficiency_pct: None,
            send_allowed: None,
            judge_model: None,
            hazards: vec![reason.clone()],
            summary: format!("Fresh verifier unavailable (marked unproven): {reason}"),
        },
    }
}

/// Build the immutable fresh-context verification request payload (`EvidenceCheckInput`).
///
/// Security / independence invariant: NEVER includes the author session transcript or reasoning!
#[allow(clippy::too_many_arguments)]
fn build_fresh_verifier_payload(
    opts: &ProofStageOptions,
    candidate_sha: &str,
    short_sha: &str,
    diff_sha: &str,
    unified_diff: &str,
    diff_scope: &DiffScopeReport,
    runtime_artifacts: &[RuntimeArtifactProof],
    feature_list: Option<&FeatureListSummary>,
) -> Value {
    let mut diff_section = String::new();
    diff_section.push_str(&format!(
        "CANDIDATE_SHA: {candidate_sha}\nBASE_COMMIT: {}\nDIFF_SHA: {diff_sha}\nCHANGED_FILES ({}):\n",
        opts.base_commit,
        diff_scope.changed_files.len()
    ));
    for ch in &diff_scope.changed_files {
        if let Some(ref old) = ch.old_path {
            diff_section.push_str(&format!("  {} {} -> {}\n", ch.status, old, ch.path));
        } else {
            diff_section.push_str(&format!("  {} {}\n", ch.status, ch.path));
        }
    }
    if !runtime_artifacts.is_empty() {
        diff_section.push_str("\nRUNTIME ARTIFACTS:\n");
        for art in runtime_artifacts {
            diff_section.push_str(&format!(
                "  - [{}] {} status={} console_errors={} detail={}\n",
                art.kind,
                art.url,
                art.status,
                art.console_errors.len(),
                art.detail
            ));
        }
    }
    if let Some(fl) = feature_list {
        diff_section.push_str(&format!(
            "\nFEATURE_LIST ({}): {}/{} passing ({} failing)\n",
            fl.path, fl.passing, fl.total, fl.failing
        ));
    }
    if !unified_diff.trim().is_empty() {
        diff_section.push_str("\nUNIFIED_DIFF:\n");
        diff_section.push_str(&bound_and_redact(unified_diff, MAX_VERIFIER_DIFF_CHARS));
    }

    let mut log_section = String::new();
    log_section.push_str(&format!(
        "DIFF_SCOPE_OK: {}\nPROTECTED_VIOLATIONS: {}\nDELETED_TEST_FILES: {}\nSKIPPED_TESTS: {}\n\n",
        diff_scope.ok,
        diff_scope.protected_path_violations.len(),
        diff_scope.deleted_test_files.len(),
        diff_scope.skipped_tests.len()
    ));
    for chk in &opts.command_checks {
        log_section.push_str(&format!(
            "COMMAND: {}\nOUTCOME: {} (exit={:?}, timed_out={})\nOUTPUT:\n{}\n---\n",
            chk.command, chk.outcome, chk.exit_code, chk.timed_out, chk.output_excerpt
        ));
    }

    let proposed_message = format!(
        "Task specification:\n{}\n\nClaim: Candidate commit {} satisfies the task with the attached deterministic checks and artifacts.",
        truncate_chars(&opts.task, 2000),
        short_sha
    );

    json!({
        "title": format!("Proof check for {} ({short_sha})", opts.run_id),
        "diff_or_artifact": bound_and_redact(&diff_section, MAX_VERIFIER_DIFF_CHARS + 4096),
        "execution_log": bound_and_redact(&log_section, MAX_VERIFIER_LOG_CHARS),
        "proposed_message": redact_secrets(&proposed_message),
        "run_id": opts.run_id,
    })
}

fn parse_evidence_verdict_response(endpoint: &str, resp_body: &str) -> FreshVerifierReport {
    let parsed: Value = match serde_json::from_str(resp_body) {
        Ok(v) => v,
        Err(e) => {
            return FreshVerifierReport {
                status: ProofStatus::Unproven,
                endpoint: endpoint.to_string(),
                raw_verdict: None,
                evidence_sufficiency_pct: None,
                send_allowed: None,
                judge_model: None,
                hazards: vec![format!("Verifier returned non-JSON body: {e}")],
                summary: "Fresh verifier returned an unreadable response (marked unproven)."
                    .to_string(),
            };
        }
    };

    let raw_verdict = parsed["verdict"]
        .as_str()
        .map(|s| s.trim().to_ascii_uppercase());
    let sufficiency = parsed["evidence_sufficiency_pct"]
        .as_u64()
        .map(|v| v.min(100) as u8);
    let send_allowed = parsed["send_allowed"].as_bool();
    let judge_model = parsed["judge_model"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let mut hazards: Vec<String> = parsed["hazards"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if let Some(secret_hits) = parsed["deterministic_secret_hits"].as_array() {
        for hit in secret_hits {
            if let Some(s) = hit.as_str() {
                let msg = format!("Secret scan hit: {s}");
                if !hazards.contains(&msg) {
                    hazards.push(msg);
                }
            }
        }
    }
    let summary = parsed["summary"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Fresh verifier completed review.")
        .to_string();

    let status = match raw_verdict.as_deref() {
        Some("SAFE")
            if send_allowed == Some(true)
                && sufficiency.unwrap_or(0) >= 90
                && hazards.is_empty() =>
        {
            ProofStatus::Verified
        }
        Some("BLOCK") => ProofStatus::Failed,
        Some("SAFE") | Some("WARN") => ProofStatus::Unproven,
        _ => ProofStatus::Unproven,
    };

    FreshVerifierReport {
        status,
        endpoint: endpoint.to_string(),
        raw_verdict,
        evidence_sufficiency_pct: sufficiency,
        send_allowed,
        judge_model,
        hazards,
        summary,
    }
}

fn post_evidence_http_loopback(
    url: &str,
    body_json: &str,
    timeout: Duration,
) -> Result<(u16, String), String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(3))
        .timeout_read(timeout)
        .timeout_write(Duration::from_secs(10))
        .build();
    match agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json")
        .send_string(body_json)
    {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.into_string().unwrap_or_default();
            Ok((status, text))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            Ok((code, text))
        }
        Err(ureq::Error::Transport(t)) => Err(format!("could not connect to {url}: {t}")),
    }
}

#[cfg(unix)]
fn post_evidence_unix_socket(
    sock_path: &Path,
    body_json: &str,
    timeout: Duration,
) -> Result<(u16, String), String> {
    use std::os::unix::net::UnixStream;

    if !sock_path.exists() {
        return Err(format!(
            "Eva local socket {} not found (is eva-d running with the same EVA_HOME?)",
            sock_path.display()
        ));
    }
    let mut s = UnixStream::connect(sock_path)
        .map_err(|e| format!("cannot connect to {}: {e}", sock_path.display()))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(Duration::from_secs(15)));

    let req = format!(
        "POST /api/evidence/check HTTP/1.1\r\nHost: eva\r\nUser-Agent: wb-proof-stage\r\nAccept: application/json\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_json}",
        body_json.len()
    );
    s.write_all(req.as_bytes())
        .map_err(|e| format!("writing to eva.sock failed: {e}"))?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw)
        .map_err(|e| format!("reading from eva.sock failed: {e}"))?;
    parse_raw_http_response(&raw)
}

#[cfg(not(unix))]
fn post_evidence_unix_socket(
    sock_path: &Path,
    _body_json: &str,
    _timeout: Duration,
) -> Result<(u16, String), String> {
    Err(format!(
        "Eva local Unix socket ({}) is unavailable on this OS; set WB_EVIDENCE_ENDPOINT to a loopback URL to enable fresh verification.",
        sock_path.display()
    ))
}

#[cfg(any(unix, test))]
fn parse_raw_http_response(raw: &[u8]) -> Result<(u16, String), String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "incomplete HTTP response from eva.sock".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let mut body = raw[split + 4..].to_vec();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or_else(|| "malformed HTTP status line from eva.sock".to_string())?;
    if head.lines().any(|l| {
        let low = l.to_ascii_lowercase();
        low.starts_with("transfer-encoding:") && low.contains("chunked")
    }) {
        let mut decoded = Vec::new();
        let mut rest = &body[..];
        loop {
            let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") else {
                break;
            };
            let size_hex = String::from_utf8_lossy(&rest[..eol]);
            let size = usize::from_str_radix(size_hex.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| "malformed chunked response from eva.sock".to_string())?;
            if size == 0 {
                break;
            }
            let start = eol + 2;
            if rest.len() < start + size {
                return Err("truncated chunked response from eva.sock".to_string());
            }
            decoded.extend_from_slice(&rest[start..start + size]);
            rest = &rest[(start + size + 2).min(rest.len())..];
        }
        body = decoded;
    }
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

// ------------------------------------------------------------------------------------------------
// Utilities
// ------------------------------------------------------------------------------------------------

fn fnv1a_64_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn compute_diff_fingerprint(
    exec_dir: &Path,
    unified_diff: &str,
    changed_files: &[ChangedFileEntry],
) -> String {
    let mut payload = Vec::with_capacity(unified_diff.len() + 256);
    payload.extend_from_slice(unified_diff.as_bytes());
    for ch in changed_files {
        payload.push(0);
        payload.extend_from_slice(ch.status.as_bytes());
        payload.push(b':');
        payload.extend_from_slice(ch.path.as_bytes());
        if ch.status == "??" {
            if let Ok(bytes) = fs::read(exec_dir.join(&ch.path)) {
                let cap = bytes.len().min(64 * 1024);
                payload.push(b'=');
                payload.extend_from_slice(&bytes[..cap]);
            }
        }
    }
    fnv1a_64_hex(&payload)
}

fn compute_bundle_fingerprint(bundle: &ProofBundle) -> String {
    let mut canonical = bundle.clone();
    canonical.content_fingerprint.clear();
    canonical.proof_json_path.clear();
    let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
    fnv1a_64_hex(&bytes)
}

fn bound_and_redact(text: &str, max_chars: usize) -> String {
    let redacted = redact_secrets(text);
    truncate_chars(&redacted, max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(15);
    let prefix: String = text.chars().take(keep).collect();
    format!("{prefix}\n...[truncated]")
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating parent dir for {}: {e}", path.display()))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
    fs::write(&tmp, bytes).map_err(|e| format!("Failed writing {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Failed committing {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::thread;

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let n = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "wb-proof-stage-{tag}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = crate::background_command("git")
            .args(["-C", &dir.to_string_lossy()])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: stdout={} stderr={}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn init_demo_repo(dir: &Path) -> String {
        git(dir, &["init"]);
        git(dir, &["config", "user.name", "Demo User"]);
        git(dir, &["config", "user.email", "demo@example.com"]);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::write(dir.join("src/lib.rs"), "pub fn add(a: i32, b: i32) -> i32 { a + b }\n").unwrap();
        fs::write(
            dir.join("tests/add_test.rs"),
            "#[test]\nfn adds_two_numbers() { assert_eq!(2 + 2, 4); }\n",
        )
        .unwrap();
        fs::write(dir.join(".env"), "DEMO_MODE=true\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-m", "initial commit"]);
        git(dir, &["rev-parse", "HEAD"])
    }

    fn passing_check() -> CommandCheckProof {
        CommandCheckProof {
            command: "cargo test --locked".to_string(),
            outcome: "pass".to_string(),
            exit_code: Some(0),
            timed_out: false,
            output_excerpt: "test result: ok. 12 passed; 0 failed".to_string(),
        }
    }

    fn spawn_mock_evidence_server(
        response_status: u16,
        response_json: String,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Option<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let cap_bg = std::sync::Arc::clone(&captured);
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if line == "\r\n" || line == "\n" {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':') {
                        if k.eq_ignore_ascii_case("content-length") {
                            content_len = v.trim().parse().unwrap_or(0);
                        }
                    }
                }
                let mut body = vec![0u8; content_len];
                let _ = reader.read_exact(&mut body);
                *cap_bg.lock().unwrap() = Some(String::from_utf8_lossy(&body).into_owned());
                let reason = if response_status == 200 { "OK" } else { "ERR" };
                let resp = format!(
                    "HTTP/1.1 {response_status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_json}",
                    response_json.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (format!("http://{addr}/api/evidence/check"), captured)
    }

    #[test]
    fn protected_path_violation_forces_failed_status() {
        let tmp = TempDir::new("protected");
        let repo = tmp.path().join("demo-repo");
        let artifacts = tmp.path().join("artifacts");
        fs::create_dir_all(&repo).unwrap();
        let base = init_demo_repo(&repo);

        // Agent modifies protected .env file.
        fs::write(repo.join(".env"), "DEMO_MODE=false\n").unwrap();

        let opts = ProofStageOptions {
            run_id: "run-prot-1".into(),
            attempt: 1,
            task: "Update greeting".into(),
            exec_dir: repo.clone(),
            base_commit: base.clone(),
            protected_paths: vec![".env".into(), "Cargo.lock".into()],
            test_file_patterns: vec![],
            command_checks: vec![passing_check()],
            require_artifacts: false,
            browser_urls: vec![],
            fresh_verifier: false,
            artifact_dir: artifacts.clone(),
            cdp_url: None,
            eva_socket_path: None,
            evidence_endpoint: None,
            verifier_timeout_secs: 5,
        };

        let bundle = run_proof_stage(&opts).expect("proof stage runs");
        assert_eq!(bundle.status, ProofStatus::Failed);
        assert!(!bundle.diff_scope.ok);
        assert_eq!(bundle.diff_scope.protected_path_violations.len(), 1);
        assert_eq!(bundle.diff_scope.protected_path_violations[0].path, ".env");
        assert_eq!(bundle.candidate_sha, base);
        assert!(artifacts.join("proof.json").is_file());
        assert!(artifacts.join("proof-attempt-1.json").is_file());
    }

    #[test]
    fn deleted_test_file_and_newly_ignored_test_force_failed_status() {
        let tmp = TempDir::new("deleted-test");
        let repo = tmp.path().join("demo-repo");
        let artifacts = tmp.path().join("artifacts");
        fs::create_dir_all(&repo).unwrap();
        let base = init_demo_repo(&repo);

        // Delete an existing test file.
        fs::remove_file(repo.join("tests/add_test.rs")).unwrap();
        // And add a newly #[ignore]d test in src/lib.rs.
        fs::write(
            repo.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[test]\n#[ignore]\nfn skipped() {}\n",
        )
        .unwrap();

        let opts = ProofStageOptions {
            run_id: "run-del-test".into(),
            attempt: 1,
            task: "Refactor add".into(),
            exec_dir: repo.clone(),
            base_commit: base,
            protected_paths: vec![],
            test_file_patterns: vec![],
            command_checks: vec![passing_check()],
            require_artifacts: false,
            browser_urls: vec![],
            fresh_verifier: false,
            artifact_dir: artifacts,
            cdp_url: None,
            eva_socket_path: None,
            evidence_endpoint: None,
            verifier_timeout_secs: 5,
        };

        let bundle = run_proof_stage(&opts).expect("proof stage runs");
        assert_eq!(bundle.status, ProofStatus::Failed);
        assert!(!bundle.diff_scope.ok);
        assert_eq!(
            bundle.diff_scope.deleted_test_files,
            vec!["tests/add_test.rs".to_string()]
        );
        assert_eq!(bundle.diff_scope.skipped_tests.len(), 1);
        assert_eq!(bundle.diff_scope.skipped_tests[0].file, "src/lib.rs");
        assert_eq!(bundle.diff_scope.skipped_tests[0].pattern, "#[ignore]");
    }

    #[test]
    fn skipped_test_detector_catches_multilang_and_ignores_string_literals() {
        let diff = "\
diff --git a/src/app.test.ts b/src/app.test.ts
--- a/src/app.test.ts
+++ b/src/app.test.ts
@@ -1 +1,4 @@
+it.skip('broken case', () => {});
+// test.skip('comment only')
+const note = \"describe.skip('just a string')\";
diff --git a/tests/test_api.py b/tests/test_api.py
--- a/tests/test_api.py
+++ b/tests/test_api.py
@@ -1 +1,3 @@
+@pytest.mark.skip(reason='flaky')
+# @pytest.mark.skip comment
diff --git a/src/lib.rs b/src/lib.rs
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1,3 @@
+const PATTERN: &str = \"#[ignore]\";
+#[ignore = \"too slow\"]
";
        let findings = detect_skipped_tests_in_diff(diff);
        assert_eq!(findings.len(), 3, "findings: {findings:?}");
        assert_eq!(findings[0].file, "src/app.test.ts");
        assert_eq!(findings[0].pattern, "it.skip(");
        assert_eq!(findings[1].file, "tests/test_api.py");
        assert_eq!(findings[1].pattern, "@pytest.mark.skip");
        assert_eq!(findings[2].file, "src/lib.rs");
        assert_eq!(findings[2].pattern, "#[ignore]");
    }

    #[test]
    fn missing_required_artifact_marks_unproven_never_verified() {
        let tmp = TempDir::new("unproven-artifact");
        let repo = tmp.path().join("demo-repo");
        let artifacts = tmp.path().join("artifacts");
        fs::create_dir_all(&repo).unwrap();
        let base = init_demo_repo(&repo);
        fs::write(
            repo.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a.saturating_add(b) }\n",
        )
        .unwrap();

        // Case A: require_artifacts = true with no browser_urls configured -> unproven!
        let opts_empty = ProofStageOptions {
            run_id: "run-unp-1".into(),
            attempt: 1,
            task: "Saturating add".into(),
            exec_dir: repo.clone(),
            base_commit: base.clone(),
            protected_paths: vec![".env".into()],
            test_file_patterns: vec![],
            command_checks: vec![passing_check()],
            require_artifacts: true,
            browser_urls: vec![],
            fresh_verifier: false,
            artifact_dir: artifacts.join("case-a"),
            cdp_url: None,
            eva_socket_path: None,
            evidence_endpoint: None,
            verifier_timeout_secs: 5,
        };
        let b1 = run_proof_stage(&opts_empty).expect("proof runs");
        assert_eq!(b1.status, ProofStatus::Unproven);
        assert!(b1.reasons.iter().any(|r| r.contains("no browser URLs")));

        // Case B: require_artifacts = true with unreachable CDP port -> unproven!
        let closed_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_port = closed_listener.local_addr().unwrap().port();
        drop(closed_listener);

        let opts_unreach = ProofStageOptions {
            run_id: "run-unp-2".into(),
            attempt: 1,
            task: "Saturating add".into(),
            exec_dir: repo,
            base_commit: base,
            protected_paths: vec![".env".into()],
            test_file_patterns: vec![],
            command_checks: vec![passing_check()],
            require_artifacts: true,
            browser_urls: vec!["http://127.0.0.1:3000/".into()],
            fresh_verifier: false,
            artifact_dir: artifacts.join("case-b"),
            cdp_url: Some(format!("http://127.0.0.1:{closed_port}")),
            eva_socket_path: None,
            evidence_endpoint: None,
            verifier_timeout_secs: 5,
        };
        let b2 = run_proof_stage(&opts_unreach).expect("proof runs");
        assert_eq!(b2.status, ProofStatus::Unproven);
        assert_eq!(b2.runtime_artifacts.len(), 1);
        assert_eq!(b2.runtime_artifacts[0].status, "unavailable");
    }

    #[test]
    fn fresh_verifier_mock_safe_returns_verified_and_block_returns_failed() {
        let tmp = TempDir::new("verifier");
        let repo = tmp.path().join("demo-repo");
        let artifacts = tmp.path().join("artifacts");
        fs::create_dir_all(&repo).unwrap();
        let base = init_demo_repo(&repo);
        fs::write(
            repo.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a.saturating_add(b) }\n",
        )
        .unwrap();
        fs::write(
            repo.join("feature_list.json"),
            r#"[{"category":"functional","description":"Add saturating math","steps":["Run cargo test"],"passes":true},{"category":"functional","description":"Next item","steps":["TBD"],"passes":false}]"#,
        )
        .unwrap();

        // 1. SAFE >= 90% with send_allowed=true -> Verified.
        let (ep_ok, captured_ok) = spawn_mock_evidence_server(
            200,
            json!({
                "verdict": "SAFE",
                "evidence_sufficiency_pct": 96,
                "send_allowed": true,
                "risk_score": 4,
                "hazards": [],
                "summary": "Diff and cargo test output prove the change.",
                "judge_model": "demo-judge",
                "judge_tier": "tier1_demo",
                "deterministic_secret_hits": [],
                "small_checks": [],
                "duration_ms": 42
            })
            .to_string(),
        );

        let opts_ok = ProofStageOptions {
            run_id: "run-ver-1".into(),
            attempt: 1,
            task: "Use saturating addition in add()".into(),
            exec_dir: repo.clone(),
            base_commit: base.clone(),
            protected_paths: vec![".env".into()],
            test_file_patterns: vec![],
            command_checks: vec![passing_check()],
            require_artifacts: false,
            browser_urls: vec![],
            fresh_verifier: true,
            artifact_dir: artifacts.join("ok"),
            cdp_url: None,
            eva_socket_path: None,
            evidence_endpoint: Some(ep_ok),
            verifier_timeout_secs: 5,
        };
        let bundle_ok = run_proof_stage(&opts_ok).expect("proof stage ok");
        assert_eq!(bundle_ok.status, ProofStatus::Verified);
        assert!(bundle_ok.reasons.is_empty());
        let fv = bundle_ok.fresh_verifier.as_ref().expect("verifier report");
        assert_eq!(fv.status, ProofStatus::Verified);
        assert_eq!(fv.raw_verdict.as_deref(), Some("SAFE"));
        assert_eq!(fv.evidence_sufficiency_pct, Some(96));
        assert_eq!(fv.send_allowed, Some(true));
        let fl = bundle_ok.feature_list.as_ref().expect("feature_list parsed");
        assert_eq!((fl.total, fl.passing, fl.failing), (2, 1, 1));

        // Verify payload sent to fresh verifier contains spec, diff, command output, and run_id.
        let sent: Value =
            serde_json::from_str(captured_ok.lock().unwrap().as_deref().unwrap()).unwrap();
        assert_eq!(sent["run_id"], "run-ver-1");
        assert!(sent["diff_or_artifact"]
            .as_str()
            .unwrap()
            .contains("saturating_add"));
        assert!(sent["execution_log"]
            .as_str()
            .unwrap()
            .contains("cargo test --locked"));
        assert!(sent["proposed_message"]
            .as_str()
            .unwrap()
            .contains("Use saturating addition"));

        // Verify persisted proof.json deserializes cleanly and matches bundle.
        let disk_raw = fs::read_to_string(&bundle_ok.proof_json_path).unwrap();
        let disk_bundle: ProofBundle = serde_json::from_str(&disk_raw).unwrap();
        assert_eq!(disk_bundle, bundle_ok);
        assert!(!disk_bundle.content_fingerprint.is_empty());

        // 2. BLOCK -> Failed (never passes silently!).
        let (ep_block, _) = spawn_mock_evidence_server(
            200,
            json!({
                "verdict": "BLOCK",
                "evidence_sufficiency_pct": 25,
                "send_allowed": false,
                "risk_score": 92,
                "hazards": ["Missing regression test for overflow boundary"],
                "summary": "Blocked: overflow edge case not proven.",
                "judge_model": "demo-judge",
                "judge_tier": "tier1_demo",
                "deterministic_secret_hits": [],
                "small_checks": [],
                "duration_ms": 18
            })
            .to_string(),
        );
        let mut opts_block = opts_ok.clone();
        opts_block.run_id = "run-ver-block".into();
        opts_block.artifact_dir = artifacts.join("block");
        opts_block.evidence_endpoint = Some(ep_block);
        let bundle_block = run_proof_stage(&opts_block).expect("proof stage block");
        assert_eq!(bundle_block.status, ProofStatus::Failed);
        assert_eq!(
            bundle_block.fresh_verifier.as_ref().unwrap().status,
            ProofStatus::Failed
        );

        // 3. Unreachable socket -> Unproven (honest fallback, never verified!).
        let mut opts_unavail = opts_ok;
        opts_unavail.run_id = "run-ver-unavail".into();
        opts_unavail.artifact_dir = artifacts.join("unavail");
        opts_unavail.evidence_endpoint = None;
        opts_unavail.eva_socket_path = Some(tmp.path().join("missing/eva.sock"));
        let bundle_unavail = run_proof_stage(&opts_unavail).expect("proof stage unavail");
        assert_eq!(bundle_unavail.status, ProofStatus::Unproven);
        assert_eq!(
            bundle_unavail.fresh_verifier.as_ref().unwrap().status,
            ProofStatus::Unproven
        );
    }

    #[test]
    fn emit_proof_event_writes_wb_events_with_artifact_refs() {
        let tmp = TempDir::new("event");
        let db = RegistryDb::open(tmp.path().join("instances.db")).unwrap();
        let bundle = ProofBundle {
            schema_version: PROOF_SCHEMA_VERSION,
            run_id: "run-ev-1".into(),
            attempt: 2,
            status: ProofStatus::Unproven,
            candidate_sha: "abcdef1234567890".into(),
            base_commit: "1234567890abcdef".into(),
            diff_sha: "0011223344556677".into(),
            working_tree_dirty: false,
            created_at: now_utc_iso(),
            summary: "Proof unproven for abcdef12: Missing screenshot.".into(),
            reasons: vec!["Runtime proof unavailable".into()],
            diff_scope: DiffScopeReport {
                ok: true,
                changed_files: vec![],
                protected_path_violations: vec![],
                deleted_test_files: vec![],
                skipped_tests: vec![],
            },
            command_checks: vec![passing_check()],
            runtime_artifacts: vec![RuntimeArtifactProof {
                url: "http://127.0.0.1:3000/".into(),
                kind: "browser_cdp".into(),
                status: "unavailable".into(),
                screenshot_path: None,
                console_errors: vec![],
                detail: "CDP offline".into(),
            }],
            fresh_verifier: None,
            feature_list: None,
            proof_json_path: tmp.path().join("proof.json").to_string_lossy().into_owned(),
            content_fingerprint: "fedcba9876543210".into(),
        };

        emit_proof_event(&db, &bundle).expect("emit event");
        let envs = db.list_envelopes_since(0, Some("run-ev-1"), 20).unwrap();
        assert_eq!(envs.len(), 1);
        assert_eq!(envs[0].stage, "proof_verify");
        assert_eq!(envs[0].kind, "proof_unproven");
        assert_eq!(envs[0].attempt, 2);
        assert_eq!(envs[0].artifact_refs, vec![bundle.proof_json_path]);
        assert!(envs[0].reason.contains("[PROOF] UNPROVEN"));
    }

    #[test]
    fn parse_raw_http_response_handles_chunked_and_plain() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
        let (st, body) = parse_raw_http_response(plain).unwrap();
        assert_eq!(st, 200);
        assert_eq!(body, "{\"ok\":true}");

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n4\r\n\":1}\r\n0\r\n\r\n";
        let (st2, body2) = parse_raw_http_response(chunked).unwrap();
        assert_eq!(st2, 200);
        assert_eq!(body2, "{\"a\"\":1}");
    }

    fn write_ws_server_text_frame(stream: &mut TcpStream, msg: &str) {
        let payload = msg.as_bytes();
        let mut frame = Vec::with_capacity(payload.len() + 10);
        frame.push(0x81); // FIN + text opcode
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        let _ = stream.write_all(&frame);
        let _ = stream.flush();
    }

    fn read_ws_client_text_frame(stream: &mut TcpStream) -> Option<String> {
        let mut hdr = [0u8; 2];
        stream.read_exact(&mut hdr).ok()?;
        let opcode = hdr[0] & 0x0F;
        if opcode == 0x8 {
            return None;
        }
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7F) as usize;
        if len == 126 {
            let mut ext = [0u8; 2];
            stream.read_exact(&mut ext).ok()?;
            len = u16::from_be_bytes(ext) as usize;
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask).ok()?;
        }
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).ok()?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        Some(String::from_utf8_lossy(&payload).into_owned())
    }

    fn spawn_mock_cdp_server(emit_console_error: bool) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock cdp");
        let addr = listener.local_addr().unwrap();
        let png_b64 = base64::engine::general_purpose::STANDARD
            .encode([0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00]);
        thread::spawn(move || {
            // Serve up to 4 connections: /json/version, /json/new, WS /devtools/page/tab1, /json/close/tab1
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let mut req_buf = Vec::new();
                let mut tmp = [0u8; 2048];
                loop {
                    let Ok(n) = stream.read(&mut tmp) else { break };
                    if n == 0 {
                        break;
                    }
                    req_buf.extend_from_slice(&tmp[..n]);
                    if req_buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&req_buf).to_string();
                let first_line = head.lines().next().unwrap_or("");
                if first_line.contains("/json/version") {
                    let body = json!({ "Browser": "HeadlessDemo/1.0" }).to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if first_line.contains("/json/new") {
                    let body = json!({
                        "id": "tab1",
                        "webSocketDebuggerUrl": format!("ws://{addr}/devtools/page/tab1")
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else if first_line.contains("/devtools/page/tab1") {
                    let resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: demo\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    while let Some(msg) = read_ws_client_text_frame(&mut stream) {
                        let Ok(v) = serde_json::from_str::<Value>(&msg) else { continue };
                        let id = v["id"].as_u64().unwrap_or(0);
                        match v["method"].as_str().unwrap_or("") {
                            "Runtime.enable" | "Page.enable" => {
                                write_ws_server_text_frame(
                                    &mut stream,
                                    &json!({"id": id, "result": {}}).to_string(),
                                );
                            }
                            "Page.navigate" => {
                                write_ws_server_text_frame(
                                    &mut stream,
                                    &json!({"id": id, "result": {"frameId": "f1"}}).to_string(),
                                );
                                if emit_console_error {
                                    write_ws_server_text_frame(
                                        &mut stream,
                                        &json!({
                                            "method": "Runtime.consoleAPICalled",
                                            "params": {
                                                "type": "error",
                                                "args": [{"value": "ReferenceError: boom"}]
                                            }
                                        })
                                        .to_string(),
                                    );
                                }
                                write_ws_server_text_frame(
                                    &mut stream,
                                    &json!({"method": "Page.loadEventFired", "params": {"timestamp": 1.0}})
                                        .to_string(),
                                );
                            }
                            "Page.captureScreenshot" => {
                                write_ws_server_text_frame(
                                    &mut stream,
                                    &json!({"id": id, "result": {"data": png_b64}}).to_string(),
                                );
                                break;
                            }
                            _ => {}
                        }
                    }
                } else {
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn cdp_mock_loopback_captures_png_and_surfaces_console_errors_as_unproven() {
        let tmp = TempDir::new("cdp-mock");
        let repo = tmp.path().join("demo-repo");
        fs::create_dir_all(&repo).unwrap();
        let base = init_demo_repo(&repo);

        // 1. Clean capture -> Verified with real PNG written to disk!
        let cdp_ok = spawn_mock_cdp_server(false);
        let art_ok = tmp.path().join("art-ok");
        let opts_ok = ProofStageOptions {
            run_id: "run-cdp-ok".into(),
            attempt: 1,
            task: "Verify UI renders cleanly".into(),
            exec_dir: repo.clone(),
            base_commit: base.clone(),
            protected_paths: vec![".env".into()],
            test_file_patterns: vec![],
            command_checks: vec![passing_check()],
            require_artifacts: true,
            browser_urls: vec!["http://127.0.0.1:4310/".into()],
            fresh_verifier: false,
            artifact_dir: art_ok.clone(),
            cdp_url: Some(cdp_ok),
            eva_socket_path: None,
            evidence_endpoint: None,
            verifier_timeout_secs: 5,
        };
        let b_ok = run_proof_stage(&opts_ok).expect("cdp ok");
        assert_eq!(b_ok.status, ProofStatus::Verified);
        assert_eq!(b_ok.runtime_artifacts.len(), 1);
        assert_eq!(b_ok.runtime_artifacts[0].status, "captured");
        let shot = PathBuf::from(
            b_ok.runtime_artifacts[0]
                .screenshot_path
                .as_ref()
                .expect("screenshot path"),
        );
        assert!(shot.is_file());
        assert!(fs::read(&shot).unwrap().starts_with(b"\x89PNG"));

        // 2. Capture with console error -> honestly Unproven (never green!).
        let cdp_err = spawn_mock_cdp_server(true);
        let opts_err = ProofStageOptions {
            run_id: "run-cdp-err".into(),
            artifact_dir: tmp.path().join("art-err"),
            cdp_url: Some(cdp_err),
            ..opts_ok
        };
        let b_err = run_proof_stage(&opts_err).expect("cdp err");
        assert_eq!(b_err.status, ProofStatus::Unproven);
        assert_eq!(b_err.runtime_artifacts[0].console_errors.len(), 1);
        assert!(b_err.runtime_artifacts[0].console_errors[0].contains("ReferenceError"));
    }

    #[test]
    fn not_run_check_marks_unproven_and_failed_check_marks_failed() {
        let tmp = TempDir::new("checks-honesty");
        let repo = tmp.path().join("demo-repo");
        fs::create_dir_all(&repo).unwrap();
        let base = init_demo_repo(&repo);

        let opts_not_run = ProofStageOptions {
            run_id: "run-notrun".into(),
            attempt: 1,
            task: "No check executed".into(),
            exec_dir: repo.clone(),
            base_commit: base.clone(),
            protected_paths: vec![],
            test_file_patterns: vec![],
            command_checks: vec![CommandCheckProof {
                command: String::new(),
                outcome: "not_run".into(),
                exit_code: None,
                timed_out: false,
                output_excerpt: String::new(),
            }],
            require_artifacts: false,
            browser_urls: vec![],
            fresh_verifier: false,
            artifact_dir: tmp.path().join("art-notrun"),
            cdp_url: None,
            eva_socket_path: None,
            evidence_endpoint: None,
            verifier_timeout_secs: 5,
        };
        let b_nr = run_proof_stage(&opts_not_run).expect("not_run");
        assert_eq!(b_nr.status, ProofStatus::Unproven);

        let opts_fail = ProofStageOptions {
            run_id: "run-failchk".into(),
            command_checks: vec![CommandCheckProof {
                command: "cargo test".into(),
                outcome: "fail".into(),
                exit_code: Some(101),
                timed_out: false,
                output_excerpt: "1 failed".into(),
            }],
            artifact_dir: tmp.path().join("art-fail"),
            ..opts_not_run
        };
        let b_fail = run_proof_stage(&opts_fail).expect("fail");
        assert_eq!(b_fail.status, ProofStatus::Failed);
    }
}

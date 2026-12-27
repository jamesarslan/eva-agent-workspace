//! A successful wb process also returns summaries for blocked, unverified and paused work.
//! Only a matching, fresh registry checkpoint and positive verification allow another launch.
use super::*;
use eva_factory::CommandOutput;
use serde_json::Value;

pub(super) const MISSING: &str =
    "The Workbench result could not be verified. Check Runs and your project files before retrying.";
const HELD: &str = "Workbench needs a decision. Review this run before starting more work.";
const UNPROVEN: &str =
    "Checks, delivery or a requested review were not verified. Inspect this run.";

pub(super) struct Receipt {
    pub status: TaskStatus,
    pub message: &'static str,
    pub run_id: Option<String>,
    pub worker: Option<String>,
    pub request: Option<&'static str>,
    pub verified: Option<Verified>,
}

impl Receipt {
    pub fn blocked(message: &'static str) -> Self {
        Self {
            status: TaskStatus::Blocked,
            message,
            run_id: None,
            worker: None,
            request: None,
            verified: None,
        }
    }

    pub fn failed() -> Self {
        Self {
            status: TaskStatus::Failed,
            message: "Workbench failed. Check Runs for activity and verify your worker setup before retrying.",
            run_id: None,
            worker: None,
            request: None,
            verified: None,
        }
    }
}

fn read(output: &CommandOutput) -> Option<Value> {
    if !output.success || output.exit_code != Some(0) {
        return None;
    }
    serde_json::from_str(&output.stdout).ok()
}

fn lookup(st: &FactoriesState, id: &str) -> Option<Value> {
    let args = ["status", id, "--limit", "1", "--json"].map(str::to_owned);
    st.host
        .run_wb(&st.wb_bin(), &args)
        .ok()
        .and_then(|o| read(&o))
}

// Keep only a fingerprint. A follow-up or reopened question can change the previous
// checkpoint while we are preparing the next command.
pub(super) struct Verified {
    id: String,
    fingerprint: String,
}

fn fingerprint(status: &Value) -> String {
    digest(&(
        &status["instance"],
        &status["reply_revision"],
        &status["safety_note"],
        &status["guard_findings"],
    ))
}

impl Verified {
    pub fn recheck(&self, st: &FactoriesState) -> Result<(), &'static str> {
        if lookup(st, &self.id).is_some_and(|s| fingerprint(&s) == self.fingerprint) {
            Ok(())
        } else {
            Err("The preceding run changed or is unavailable. Check it before continuing.")
        }
    }
}

pub(super) fn check(
    st: &FactoriesState,
    recipe: &FactoryRecipe,
    task: &str,
    started: DateTime<Utc>,
    output: &CommandOutput,
) -> Receipt {
    // A run that failed or was held back ends with 1 as well, and still tells which one it was.
    let well = output.success && output.exit_code == Some(0);
    let summary = match serde_json::from_str::<Value>(&output.stdout) {
        Ok(summary) if well || summary["run_id"].is_string() && summary["error"].is_null() => summary,
        _ if well => return Receipt::blocked(MISSING),
        _ => return Receipt::failed(),
    };
    let Some(id) = summary["run_id"]
        .as_str()
        .filter(|id| crate::runs::valid_run_id(id))
    else {
        return Receipt::blocked(MISSING);
    };
    let Some(status) = lookup(st, id) else {
        return Receipt::blocked(MISSING);
    };
    let instance = &status["instance"];
    let cp = crate::runs::checkpoint(instance);
    let cfg = &cp["config"];
    let fresh = instance["started_at"].as_f64().is_some_and(|s| {
        let millis = (s * 1000.0) as i64;
        millis >= started.timestamp_millis() && millis <= Utc::now().timestamp_millis()
    });
    let worker = summary["profile"].as_str().unwrap_or_default();
    if !fresh
        || instance["instance_id"] != id
        || cp["run_id"] != id
        || instance["status"] != summary["status"]
        || cfg["task"] != task
        || cfg["repo_path"] != recipe.folder
        || cfg["workflow"] != "sdlc"
        || summary["workflow"] != "sdlc"
        || worker.is_empty()
        || cfg["profile"] != worker
        || instance["profile_id"] != worker
        || (recipe.worker != "auto" && recipe.worker != worker)
    {
        return Receipt::blocked(MISSING);
    }

    let mut result = match summary["status"].as_str() {
        Some(
            "awaiting_approval" | "awaiting_input" | "needs_input" | "paused" | "blocked"
            | "waiting",
        ) => Receipt::blocked(HELD),
        Some("failed" | "rejected" | "stopped" | "cancelled") => Receipt {
            message: "Workbench did not finish this task. Review the linked run before retrying.",
            ..Receipt::failed()
        },
        Some("completed" | "merged") if well && verified(recipe, &summary, &status, &cp) => Receipt {
            status: TaskStatus::Completed,
            message: match summary["delivery_state"].as_str() {
                Some("merged") => "Checks passed and changes merged.",
                Some("committed") => "Checks passed and changes committed on a separate branch.",
                _ => "Checks passed.",
            },
            run_id: None,
            worker: None,
            request: None,
            verified: Some(Verified {
                id: id.to_owned(),
                fingerprint: fingerprint(&status),
            }),
        },
        _ => Receipt::blocked(UNPROVEN),
    };
    result.run_id = Some(id.to_owned());
    result.worker = worker_label(st, worker);
    // This is the reason the list stopped at that moment. The run can change independently.
    result.request = match summary["status"].as_str() {
        Some("awaiting_approval") => Some("approval"),
        Some("needs_input" | "awaiting_input") => Some("input"),
        _ => None,
    };
    result
}

fn verified(recipe: &FactoryRecipe, summary: &Value, status: &Value, cp: &Value) -> bool {
    let cfg = &cp["config"];
    let delivery = summary["delivery_state"].as_str().unwrap_or_default();
    let delivered = match recipe.deliver.merge_target() {
        Some(target) => {
            summary["status"] == "merged" && delivery == "merged" && cfg["merge_into"] == target
        }
        None => {
            summary["status"] == "completed"
                && matches!(delivery, "verified" | "committed")
                && cfg["merge_into"].is_null()
        }
    };
    let checks = format!("check=pass; state={delivery}; commit=");
    delivered
        && cfg["mode"] == recipe.level.wb_mode()
        && cfg["safety"] == "turbo"
        && cfg["verify_cmd"] == recipe.combined_verify_cmd()
        && cfg["timeout_secs"] == u64::from(recipe.limits.minutes_per_run.unwrap_or_default()) * 60
        && summary["check_outcome"] == "pass"
        && cp["plan_evidence"]
            .as_str()
            .is_some_and(|s| s.starts_with(&checks))
        && status["instance"]["stage_id"] == "distil"
        && status["instance"]["diff_sha"] == summary["diff_sha"]
        && summary["diff_sha"].as_str().is_some_and(|s| !s.is_empty())
        && status["reply_revision"].is_null()
        && status["safety_note"].is_null()
        && cp["approved"] == true
        && cp["awaiting_guard_approval"] == false
        && summary["guardrails_clean"] == true
        && [summary, cp, status].iter().all(|v| {
            v["guard_findings"].is_null()
                || v["guard_findings"].as_array().is_some_and(Vec::is_empty)
        })
        && stages(recipe, summary, cp)
}

fn stages(recipe: &FactoryRecipe, summary: &Value, cp: &Value) -> bool {
    for key in [
        "critic_report",
        "reviewer_reports",
        "negative_test_report",
        "proof_report",
    ] {
        if summary[key] != cp[key] {
            return false;
        }
    }
    let critic = &summary["critic_report"];
    if (recipe.stages.critic || !critic.is_null())
        && (critic["verdict"] != "pass" || critic["no_verdict"] != false)
    {
        return false;
    }
    let reviews = &summary["reviewer_reports"];
    if recipe.stages.reviewers || !reviews.is_null() {
        let Some(rows) = reviews.as_array() else {
            return false;
        };
        if !["security", "code_quality", "architecture"]
            .iter()
            .all(|lens| rows.iter().any(|r| r["lens"] == *lens))
            || rows.iter().any(|r| {
                r["verdict"] != "approve" || r["no_verdict"] != false || r["severity"] == "high"
            })
        {
            return false;
        }
    }
    let negative = &summary["negative_test_report"];
    (!recipe.stages.negative_test && negative.is_null() || negative["status"] == "passed")
        && proof_verified(recipe, summary)
}

fn proof_verified(recipe: &FactoryRecipe, summary: &Value) -> bool {
    let proof = &summary["proof_report"];
    if proof.is_null() {
        return !recipe.proof.is_active();
    }
    let checks = proof["command_checks"].as_array();
    let artifacts = proof["runtime_artifacts"].as_array();
    proof["status"] == "verified"
        && proof["run_id"] == summary["run_id"]
        && proof["diff_scope"]["ok"] == true
        && proof["content_fingerprint"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        && checks.is_some_and(|rows| {
            rows.iter()
                .any(|r| r["command"] == recipe.combined_verify_cmd())
                && rows.iter().all(|r| {
                    r["outcome"] == "pass" && r["exit_code"] == 0 && r["timed_out"] == false
                })
        })
        && (!recipe.proof.fresh_verifier || proof["fresh_verifier"]["status"] == "verified")
        && (!recipe.proof.require_artifacts
            || artifacts.is_some_and(|rows| rows.iter().any(|r| r["status"] == "captured")))
        && recipe.proof.browser_urls.iter().all(|url| {
            artifacts.is_some_and(|rows| {
                rows.iter()
                    .any(|r| r["url"] == *url && r["status"] == "captured")
            })
        })
}

//! 2-Stage Auto-Mode Evidence Gate & Small Check Agents (v0.7.0).
//!
//! Architecture (Google Vertex Main):
//!   Stage 1 (Parallel Small Check Agents):
//!     1. Deterministic Rust Secret / Token / PII Scanner (0ms, 100% recall)
//!     2. Code, Diff & Dark-Flag Risk Check (`gemini-4-hydrogen`, FastTool lane)
//!     3. Claim vs. Execution Evidence Match (`gemini-4-hydrogen`, FastTool lane)
//!   Stage 2 (High-IQ Final Judge):
//!     - Synthesizes ONLY the compact Stage 1 reports (~1.5K tokens) on `gemini-4-neon` (Reasoning lane)
//!     - Hard Rust post-enforcement: secrets, `<90%` evidence, or Tier 4 local safe-degrade ALWAYS force `BLOCK` + `send_allowed=false`.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use eva_router::{Clock, SystemClock};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{lanes_from_models, EvidenceGateConfig, ModelsConfig};
use crate::router::{chat_with_lanes, no_progress, Lane, ModelPurpose, DEFAULT_MAX_OUTPUT_TOKENS};

/// Overall time limit for one evidence check.
pub const EVIDENCE_CHECK_TIMEOUT: Duration = Duration::from_secs(60);

/// Plain hazard and summary message when the evidence check hits its time limit.
pub const EVIDENCE_TIMEOUT_NOTE: &str =
    "The automatic check timed out after 60 seconds, so this was held for your review.";

/// Plain-language reason when the evidence judge does not answer within `timeout`.
pub fn evidence_timeout_note(timeout: Duration) -> String {
    let secs = timeout.as_secs().max(1);
    format!("The judge did not answer within {secs} seconds, so this was held for your review.")
}

/// Plain-language reason when the judge answered but found the evidence too weak.
pub fn weak_evidence_note(pct: u8) -> String {
    format!("The judge found the evidence too weak to clear this automatically ({pct}% < 90%).")
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EvidenceCheckInput {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub diff_or_artifact: String,
    #[serde(default)]
    pub execution_log: String,
    #[serde(default)]
    pub proposed_message: String,
    /// v0.9.2: the Workbench run this check belongs to (optional; the check is stored and shown on it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmallCheckResult {
    pub agent: String,
    pub model: String,
    pub tier: String,
    pub findings: String,
    pub risk_found: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvidenceVerdict {
    pub verdict: String, // SAFE | WARN | BLOCK
    pub evidence_sufficiency_pct: u8,
    pub send_allowed: bool,
    pub risk_score: u8,
    pub hazards: Vec<String>,
    pub summary: String,
    pub judge_model: String,
    pub judge_tier: String,
    pub deterministic_secret_hits: Vec<String>,
    pub small_checks: Vec<SmallCheckResult>,
    pub duration_ms: u64,
}

pub(crate) use eva_agent::secrets::{find_secret_spans, lock_ranges};

/// Deterministic zero-latency secret / credential / JWT leak scanner.
pub fn scan_deterministic_secrets(text: &str) -> Vec<String> {
    let mut hits: Vec<String> = Vec::new();
    for sp in find_secret_spans(text) {
        let msg = sp.label.to_string();
        if !hits.contains(&msg) {
            hits.push(msg);
        }
    }
    hits
}

fn extract_json_object(raw: &str) -> Option<Value> {
    let s = raw.trim();
    let start = s.find('{')?;
    let end = s.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&s[start..=end]).ok()
}

/// Plain hazard message when the deterministic secret scanner matches a pattern.
pub fn secret_scan_hazard(hit: &str) -> String {
    format!("Secret check found a possible credential: {hit}.")
}

/// Plain hazard message when the read-only backup model ran the review.
pub const BACKUP_MODEL_EVIDENCE_NOTE: &str =
    "The review used the read-only backup model, so it cannot clear this automatically. Please check it yourself before sending or merging.";

/// Plain hazard message when the automatic check did not return structured JSON.
pub const UNSTRUCTURED_VERDICT_NOTE: &str =
    "The automatic check did not return a clear result, so this was held for your review.";

/// Hard Rust safety post-enforcement that NO LLM output can bypass.
pub fn enforce_hard_safety_rules(
    mut verdict: EvidenceVerdict,
    any_tier4_used: bool,
) -> EvidenceVerdict {
    if !verdict.deterministic_secret_hits.is_empty() {
        verdict.verdict = "BLOCK".into();
        verdict.send_allowed = false;
        verdict.risk_score = verdict.risk_score.max(95);
        for h in &verdict.deterministic_secret_hits {
            let msg = secret_scan_hazard(h);
            if !verdict.hazards.contains(&msg) {
                verdict.hazards.push(msg);
            }
        }
    }
    if any_tier4_used {
        verdict.verdict = "BLOCK".into();
        verdict.send_allowed = false;
        verdict.evidence_sufficiency_pct = 0;
        verdict.risk_score = verdict.risk_score.max(90);
        let note = BACKUP_MODEL_EVIDENCE_NOTE.to_string();
        if !verdict.hazards.contains(&note) {
            verdict.hazards.push(note);
        }
    }
    if verdict.evidence_sufficiency_pct < 90 || verdict.verdict != "SAFE" {
        verdict.send_allowed = false;
        if verdict.evidence_sufficiency_pct < 90 && verdict.hazards.is_empty() {
            verdict.hazards.push(weak_evidence_note(verdict.evidence_sufficiency_pct));
        }
        if verdict.verdict == "SAFE" && verdict.evidence_sufficiency_pct < 90 {
            verdict.verdict = "WARN".into();
        }
    }
    verdict
}

#[allow(dead_code)]
pub fn run_evidence_gate(models: &ModelsConfig, input: &EvidenceCheckInput) -> EvidenceVerdict {
    run_evidence_gate_lanes(&lanes_from_models(models), input)
}

/// Run the evidence gate using the settings from `[evidence_gate]`.
#[allow(dead_code)]
pub fn run_evidence_gate_with_config(
    models: &ModelsConfig,
    gate_cfg: &EvidenceGateConfig,
    input: &EvidenceCheckInput,
) -> EvidenceVerdict {
    run_evidence_gate_lanes_with_config(&lanes_from_models(models), gate_cfg, input)
}

pub fn run_evidence_gate_lanes(lanes: &[Lane], input: &EvidenceCheckInput) -> EvidenceVerdict {
    run_evidence_gate_lanes_with_timeout(lanes, input, EVIDENCE_CHECK_TIMEOUT)
}

/// Same as [`run_evidence_gate_lanes`] with a custom overall deadline (used by tests).
pub fn run_evidence_gate_lanes_with_timeout(
    lanes: &[Lane],
    input: &EvidenceCheckInput,
    timeout: Duration,
) -> EvidenceVerdict {
    let gate_cfg = EvidenceGateConfig {
        judges: 1,
        timeout_secs: Some(timeout.as_secs().max(1)),
        small_checks: false,
    };
    run_evidence_gate_inner(
        lanes,
        &gate_cfg,
        input,
        Some(timeout),
        Some(EVIDENCE_TIMEOUT_NOTE),
        &SystemClock,
    )
}

/// Run the evidence gate on `lanes` using `[evidence_gate]` settings.
#[allow(dead_code)]
pub fn run_evidence_gate_lanes_with_config(
    lanes: &[Lane],
    gate_cfg: &EvidenceGateConfig,
    input: &EvidenceCheckInput,
) -> EvidenceVerdict {
    run_evidence_gate_lanes_with_config_and_clock(lanes, gate_cfg, input, &SystemClock)
}

/// Same as [`run_evidence_gate_lanes_with_config`] with an injectable clock for deterministic tests.
#[allow(dead_code)]
pub fn run_evidence_gate_lanes_with_config_and_clock(
    lanes: &[Lane],
    gate_cfg: &EvidenceGateConfig,
    input: &EvidenceCheckInput,
    clock: &dyn Clock,
) -> EvidenceVerdict {
    run_evidence_gate_inner(lanes, gate_cfg, input, gate_cfg.timeout(), None, clock)
}

fn verdict_rank(v: &str) -> u8 {
    match v {
        "SAFE" => 0,
        "WARN" => 1,
        _ => 2,
    }
}

struct ParsedJudge {
    verdict: String,
    ev_pct: u8,
    send_ok: bool,
    risk_score: u8,
    hazards: Vec<String>,
    summary: String,
    model: String,
    tier: String,
    tier4: bool,
}

fn parse_judge_reply(reply: eva_router::RouterReply) -> ParsedJudge {
    let tier4 = reply.read_only || reply.tier_used == "tier4_fedora_local" || reply.tier_used == "offline";
    let parsed = extract_json_object(&reply.content);
    let (verdict, ev_pct, send_ok, risk_score, hazards, summary) = if let Some(v) = parsed {
        let vs = v["verdict"].as_str().unwrap_or("BLOCK").to_uppercase();
        let norm_v = match vs.as_str() {
            "SAFE" | "WARN" | "BLOCK" => vs,
            _ => "BLOCK".into(),
        };
        let ep = v["evidence_sufficiency_pct"].as_u64().unwrap_or(0).min(100) as u8;
        let sa = v["send_allowed"].as_bool().unwrap_or(false);
        let rs = v["risk_score"].as_u64().unwrap_or(80).min(100) as u8;
        let hz = v["hazards"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default();
        let sum = v["summary"].as_str().unwrap_or("Judge completed review.").to_string();
        (norm_v, ep, sa, rs, hz, sum)
    } else {
        (
            "BLOCK".into(),
            0,
            false,
            90,
            vec![UNSTRUCTURED_VERDICT_NOTE.into()],
            reply.content.chars().take(240).collect(),
        )
    };
    ParsedJudge {
        verdict,
        ev_pct,
        send_ok,
        risk_score,
        hazards,
        summary,
        model: reply.model_used,
        tier: reply.tier_used,
        tier4,
    }
}

const CHECK_CODE_FLAG_SYS: &str = "You are Small Check Agent 1 (Code, Migration & Dark-Flag Risk). Inspect the diff/artifact ONLY for: (1) disabled-by-default release feature flags flipped true, (2) destructive DB migrations (`DROP COLUMN`, `DROP TABLE`, `TRUNCATE`), (3) prod/`main` branch writes, (4) breaking API changes. Reply in <=5 crisp telegraphic bullets starting with `RISK:` or `CLEAR:`.";

const CHECK_CLAIM_SYS: &str = "You are Small Check Agent 2 (Evidence & Claim Verifier). Compare the proposed outbound email/Slack/PR claim strictly against the execution log. Flag ANY unverified claim, skipped/NOT_RUN check, 401/500/CloudWatch error, or missing proof. Reply in <=5 crisp telegraphic bullets starting with `RISK:` or `CLEAR:`.";

const FINAL_JUDGE_SYS: &str = "You are the High-Intelligence Auto-Mode Final Judge. Given the 3 compact check reports, output ONLY a valid JSON object (no prose):\n\
{\"verdict\":\"SAFE\"|\"WARN\"|\"BLOCK\",\"evidence_sufficiency_pct\":0,\"send_allowed\":false,\"risk_score\":0,\"hazards\":[\"short hazard\"],\"summary\":\"1-2 sentence executive decision\"}\n\
Rules: BLOCK if any dark flag flipped, destructive migration, secret/PII leak, CloudWatch 5xx error, or false verification claim exists. Only return SAFE + send_allowed=true when evidence_sufficiency_pct >= 90 and zero hazards.";

const SINGLE_STAGE_JUDGE_SYS: &str = "You are the Auto-Mode Evidence Judge. Inspect the diff/artifact, execution log, proposed message, and deterministic secret scan for: \
(1) disabled-by-default release feature flags flipped true, destructive DB migrations (`DROP COLUMN`, `DROP TABLE`, `TRUNCATE`), prod/`main` branch writes, or breaking API changes; \
(2) unverified claims, skipped/NOT_RUN checks, 401/500/CloudWatch errors, or missing proof; \
(3) any secret/PII leak.\n\
Output ONLY a valid JSON object (no prose):\n\
{\"verdict\":\"SAFE\"|\"WARN\"|\"BLOCK\",\"evidence_sufficiency_pct\":0,\"send_allowed\":false,\"risk_score\":0,\"hazards\":[\"short hazard\"],\"summary\":\"1-2 sentence executive decision\"}\n\
Rules: BLOCK if any dark flag flipped, destructive migration, secret/PII leak, CloudWatch 5xx error, or false verification claim exists. Only return SAFE + send_allowed=true when evidence_sufficiency_pct >= 90 and zero hazards.";

fn run_stage1_and_judges(
    active_lanes: &[Lane],
    gate_cfg: &EvidenceGateConfig,
    input: &EvidenceCheckInput,
    secret_check: SmallCheckResult,
) -> (Vec<SmallCheckResult>, Vec<ParsedJudge>) {
    let (small_checks, judge_sys, judge_prompt) = if gate_cfg.small_checks {
        let l1 = active_lanes.to_vec();
        let diff_in = format!(
            "TITLE: {}\n\nDIFF / ARTIFACT:\n{}",
            input.title,
            if input.diff_or_artifact.trim().is_empty() { "(none provided)" } else { &input.diff_or_artifact }
        );
        let h_code = thread::spawn(move || {
            let sys = CHECK_CODE_FLAG_SYS;
            let r = chat_with_lanes(
                &l1,
                "CheckAgent-Code",
                ModelPurpose::FastTool,
                sys,
                &[],
                &diff_in,
                &no_progress,
                DEFAULT_MAX_OUTPUT_TOKENS,
            );
            let risk = r.content.to_uppercase().contains("RISK:");
            SmallCheckResult {
                agent: "code_flag_risk".into(),
                model: r.model_used,
                tier: r.tier_used,
                findings: r.content,
                risk_found: risk,
            }
        });

        let l2 = active_lanes.to_vec();
        let ev_in = format!(
            "TITLE: {}\n\nEXECUTION LOG / TEST EVIDENCE:\n{}\n\nPROPOSED OUTBOUND MESSAGE / CLAIM:\n{}",
            input.title,
            if input.execution_log.trim().is_empty() { "(no execution log provided)" } else { &input.execution_log },
            if input.proposed_message.trim().is_empty() { "(no outbound message provided)" } else { &input.proposed_message }
        );
        let h_claim = thread::spawn(move || {
            let sys = CHECK_CLAIM_SYS;
            let r = chat_with_lanes(
                &l2,
                "CheckAgent-Evidence",
                ModelPurpose::FastTool,
                sys,
                &[],
                &ev_in,
                &no_progress,
                DEFAULT_MAX_OUTPUT_TOKENS,
            );
            let risk = r.content.to_uppercase().contains("RISK:");
            SmallCheckResult {
                agent: "evidence_claim_match".into(),
                model: r.model_used,
                tier: r.tier_used,
                findings: r.content,
                risk_found: risk,
            }
        });

        let c1 = h_code.join().unwrap_or_else(|_| SmallCheckResult {
            agent: "code_flag_risk".into(),
            model: "error".into(),
            tier: "offline".into(),
            findings: "RISK: code_flag_risk check agent panicked".into(),
            risk_found: true,
        });
        let c2 = h_claim.join().unwrap_or_else(|_| SmallCheckResult {
            agent: "evidence_claim_match".into(),
            model: "error".into(),
            tier: "offline".into(),
            findings: "RISK: evidence_claim_match check agent panicked".into(),
            risk_found: true,
        });

        let prompt = format!(
            "TITLE: {}\n\n[CHECK 1 — CODE/FLAG RISK ({})]\n{}\n\n[CHECK 2 — EVIDENCE/CLAIM MATCH ({})]\n{}\n\n[CHECK 3 — DETERMINISTIC SECRET SCAN]\n{}",
            input.title, c1.model, c1.findings, c2.model, c2.findings, secret_check.findings
        );
        let sys = FINAL_JUDGE_SYS;
        (vec![c1, c2, secret_check], sys, prompt)
    } else {
        let prompt = format!(
            "TITLE: {}\n\nDIFF / ARTIFACT:\n{}\n\nEXECUTION LOG / TEST EVIDENCE:\n{}\n\nPROPOSED OUTBOUND MESSAGE / CLAIM:\n{}\n\nDETERMINISTIC SECRET SCAN:\n{}",
            input.title,
            if input.diff_or_artifact.trim().is_empty() { "(none provided)" } else { &input.diff_or_artifact },
            if input.execution_log.trim().is_empty() { "(no execution log provided)" } else { &input.execution_log },
            if input.proposed_message.trim().is_empty() { "(no outbound message provided)" } else { &input.proposed_message },
            secret_check.findings,
        );
        let sys = SINGLE_STAGE_JUDGE_SYS;
        (vec![secret_check], sys, prompt)
    };

    let judge_count = gate_cfg.effective_judges();
    let mut parsed_judges = Vec::with_capacity(judge_count);
    for idx in 0..judge_count {
        let dot_name = if judge_count == 1 {
            "EvidenceJudge".to_string()
        } else {
            format!("EvidenceJudge-{}", idx + 1)
        };
        let reply = chat_with_lanes(
            active_lanes,
            &dot_name,
            ModelPurpose::Reasoning,
            judge_sys,
            &[],
            &judge_prompt,
            &no_progress,
            DEFAULT_MAX_OUTPUT_TOKENS,
        );
        parsed_judges.push(parse_judge_reply(reply));
    }

    (small_checks, parsed_judges)
}

fn run_evidence_gate_inner(
    lanes: &[Lane],
    gate_cfg: &EvidenceGateConfig,
    input: &EvidenceCheckInput,
    timeout: Option<Duration>,
    fixed_timeout_note: Option<&str>,
    clock: &dyn Clock,
) -> EvidenceVerdict {
    let started_ms = clock.now_ms();
    let combined = format!(
        "{}\n{}\n{}\n{}",
        input.title, input.diff_or_artifact, input.execution_log, input.proposed_message
    );
    let secret_hits = scan_deterministic_secrets(&combined);

    let secret_check = SmallCheckResult {
        agent: "deterministic_secret_scan".into(),
        model: "rust/deterministic".into(),
        tier: "local_rust".into(),
        findings: if secret_hits.is_empty() {
            "CLEAR: 0 secret/token/JWT patterns detected.".into()
        } else {
            format!("RISK: {}", secret_hits.join("; "))
        },
        risk_found: !secret_hits.is_empty(),
    };

    let active_lanes: Vec<Lane> = if let Some(limit) = timeout {
        let lane_timeout_secs = limit.as_secs().max(1);
        lanes
            .iter()
            .cloned()
            .map(|mut l| {
                if l.limits.timeout_secs == 0 || l.limits.timeout_secs > lane_timeout_secs {
                    l.limits.timeout_secs = lane_timeout_secs;
                }
                l
            })
            .collect()
    } else {
        lanes.to_vec()
    };

    let (small_checks, parsed_judges) = if let Some(limit) = timeout {
        let worker_cfg = gate_cfg.clone();
        let worker_input = input.clone();
        let worker_secret = secret_check.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let out = run_stage1_and_judges(&active_lanes, &worker_cfg, &worker_input, worker_secret);
            let _ = tx.send(out);
        });
        match rx.recv_timeout(limit) {
            Ok(out) => out,
            Err(_) => {
                let note = fixed_timeout_note
                    .map(str::to_string)
                    .unwrap_or_else(|| evidence_timeout_note(limit));
                let mut hazards: Vec<String> = secret_hits.iter().map(|h| secret_scan_hazard(h)).collect();
                hazards.push(note.clone());
                return EvidenceVerdict {
                    verdict: "BLOCK".into(),
                    evidence_sufficiency_pct: 0,
                    send_allowed: false,
                    risk_score: 100,
                    hazards,
                    summary: note,
                    judge_model: "timeout".into(),
                    judge_tier: "timeout".into(),
                    deterministic_secret_hits: secret_hits,
                    small_checks: vec![secret_check],
                    duration_ms: clock.now_ms().saturating_sub(started_ms),
                };
            }
        }
    } else {
        run_stage1_and_judges(&active_lanes, gate_cfg, input, secret_check)
    };

    let small_check_tier4 = small_checks
        .iter()
        .any(|c| c.tier == "tier4_fedora_local" || c.tier == "offline");
    let any_tier4 = small_check_tier4 || parsed_judges.iter().any(|j| j.tier4);

    let mut combined_verdict = "SAFE".to_string();
    let mut combined_ev_pct = 100u8;
    let mut combined_send_ok = true;
    let mut combined_risk_score = 0u8;
    let mut combined_hazards: Vec<String> = Vec::new();
    let mut combined_summary = String::new();
    let mut best_rank = 0u8;
    let mut judge_model = String::new();
    let mut judge_tier = String::new();

    for (idx, j) in parsed_judges.into_iter().enumerate() {
        let r = verdict_rank(&j.verdict);
        if idx == 0 || r > best_rank {
            best_rank = r;
            combined_verdict = j.verdict;
            combined_summary = j.summary;
            judge_model = j.model;
            judge_tier = j.tier;
        }
        combined_ev_pct = combined_ev_pct.min(j.ev_pct);
        combined_send_ok &= j.send_ok;
        combined_risk_score = combined_risk_score.max(j.risk_score);
        for h in j.hazards {
            if !combined_hazards.contains(&h) {
                combined_hazards.push(h);
            }
        }
    }

    let raw_verdict = EvidenceVerdict {
        verdict: combined_verdict,
        evidence_sufficiency_pct: combined_ev_pct,
        send_allowed: combined_send_ok,
        risk_score: combined_risk_score,
        hazards: combined_hazards,
        summary: combined_summary,
        judge_model,
        judge_tier,
        deterministic_secret_hits: secret_hits,
        small_checks,
        duration_ms: clock.now_ms().saturating_sub(started_ms),
    };

    enforce_hard_safety_rules(raw_verdict, any_tier4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn deterministic_secret_scanner_catches_tokens_and_hard_blocks() {
        let hits = scan_deterministic_secrets("Debug: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc.def and xoxb-123");
        assert!(hits.len() >= 2);

        let fake_safe = EvidenceVerdict {
            verdict: "SAFE".into(),
            evidence_sufficiency_pct: 95,
            send_allowed: true,
            risk_score: 5,
            hazards: vec![],
            summary: "Looks fine".into(),
            judge_model: "vertex/gemini-4-neon".into(),
            judge_tier: "tier1_vertex_adc".into(),
            deterministic_secret_hits: hits,
            small_checks: vec![],
            duration_ms: 10,
        };
        let enforced = enforce_hard_safety_rules(fake_safe, false);
        assert_eq!(enforced.verdict, "BLOCK");
        assert!(!enforced.send_allowed);
    }

    #[test]
    fn wrapped_credentials_preserve_unrelated_lines_and_configuration_examples() {
        let value = ["synthetic", "private", "fixture"].join("-");
        for input in [
            format!("Réponse\n{{\"api_key\":\r\n   \"{value}\"}}\nEnd"),
            format!("client_secret =\n  '{value}'\nEnd"),
            format!("Authorization: Bearer\t  {value}\nEnd"),
        ] {
            let spans = find_secret_spans(&input);
            assert_eq!(spans.len(), 1);
            assert!(input[spans[0].start..spans[0].end] == value);
        }
        for safe in [
            "api_key:\nUse the configured value.",
            "password:\nSet this in the provider settings.",
            "client_secret =\n  \"$CLIENT_SECRET\"",
            "{\"password\":\n  \"example\", \"enabled\":true}",
            "const bearer = getHeader();",
        ] {
            assert!(find_secret_spans(safe).is_empty());
        }
    }

    #[test]
    fn broadened_secret_scanner_catches_provider_keys_without_false_positives() {
        let google = format!("{}{}", "AIza", "SyDummyKeyForLocalUnitTest_12345");
        let oauth = format!("{}{}", "ya29.", "a0ARrdaM9FakeOAuthToken1234567890");
        let openai = format!("{}{}", "sk-", "proj-abcdefghijklmnopqrstuvwxyz1234");
        let generic_sk = format!("{}{}", "sk-", "testsecret1234567890");
        let xai = format!("{}{}", "xai-", "A9cde".repeat(12));
        let hf = format!("{}{}", "hf_", "AbCdEfGhIjKlMnOpQrStUvWxYz1234");
        let gl = format!("{}{}", "glpat-", "AbCdEfGhIjKlMnOpQrSt");
        let stripe = format!("{}{}", "whsec_", "1234567890abcdef123456");
        let telegram = format!("Bot 123456789:{}{}", "A", "bC-dE".repeat(6) + "f_12");
        let short_telegram = telegram.trim_end_matches("12");
        let telegram_url = telegram.replace("Bot ", "https://api.example.com/bot") + "/getMe";
        let url_cred = "postgres://admin:superSecretPass99@db.example.com:5432/app";
        let pem = format!(
            "-----BEGIN {}-----\nMIIBVQIBADANBgkqhkiG9w0BAQEFAASCAT8=\n-----END {}-----",
            "EC PRIVATE KEY", "EC PRIVATE KEY"
        );
        let inline_api = "api_key=myVerySecretKeyValue99";

        for sample in [
            google.as_str(),
            oauth.as_str(),
            openai.as_str(),
            generic_sk.as_str(),
            xai.as_str(),
            hf.as_str(),
            gl.as_str(),
            stripe.as_str(),
            telegram.as_str(),
            short_telegram,
            telegram_url.as_str(),
            url_cred,
            pem.as_str(),
            inline_api,
        ] {
            let spans = find_secret_spans(sample);
            assert!(
                !spans.is_empty(),
                "expected secret span match for sample: {sample}"
            );
            assert!(!scan_deterministic_secrets(sample).is_empty());
        }

        // Negative cases: normal prose, hyphenated words, placeholders, lock tokens.
        for safe in [
            "Please ask-assistant to review Cargo.toml and cargo test.",
            "Remember disk-cache rules and task-runner settings.",
            "https://user:<password>@example.com/db",
            "api_key=$MY_ENV_VAR password=***",
            "Order 123456789:A12 was sent at 10:45.",
            "Use $$GOOGLE_KEY_ABCD1234:L$$ when invoking the CLI.",
        ] {
            assert!(
                find_secret_spans(safe).is_empty(),
                "unexpected secret match for safe input: {safe}"
            );
        }
    }

    #[test]
    fn tier4_safe_degrade_and_low_evidence_always_block_send() {
        let v = EvidenceVerdict {
            verdict: "SAFE".into(),
            evidence_sufficiency_pct: 99,
            send_allowed: true,
            risk_score: 0,
            hazards: vec![],
            summary: "ok".into(),
            judge_model: "Qwen3.5-9B".into(),
            judge_tier: "tier4_fedora_local".into(),
            deterministic_secret_hits: vec![],
            small_checks: vec![],
            duration_ms: 10,
        };
        let enforced = enforce_hard_safety_rules(v, true);
        assert_eq!(enforced.verdict, "BLOCK");
        assert!(!enforced.send_allowed);
        assert_eq!(enforced.evidence_sufficiency_pct, 0);
    }

    fn start_standin_openai_server(
        max_requests: usize,
        handler: impl Fn(usize, &str) -> Option<String> + Send + 'static,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let bodies_bg = Arc::clone(&bodies);
        thread::spawn(move || {
            for idx in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    let n = match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buf.extend_from_slice(&chunk[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let hdr = String::from_utf8_lossy(&buf[..pos]);
                            for line in hdr.lines() {
                                if let Some((k, v)) = line.split_once(':') {
                                    if k.eq_ignore_ascii_case("content-length") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(he) = header_end {
                        if buf.len() >= he + content_len {
                            break;
                        }
                    }
                }
                let body = header_end
                    .map(|he| String::from_utf8_lossy(&buf[he..buf.len().min(he + content_len)]).to_string())
                    .unwrap_or_default();
                bodies_bg.lock().unwrap().push(body.clone());
                if let Some(resp_json) = handler(idx, &body) {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_json.len(),
                        resp_json
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                } else {
                    thread::sleep(Duration::from_secs(5));
                }
            }
        });
        (format!("http://{addr}/v1"), bodies)
    }

    fn local_test_lane(base_url: String) -> Lane {
        Lane {
            id: "local-demo".into(),
            label: "Local demo".into(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url,
                model: "demo-small".into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: 30,
                max_output_tokens: None,
                thinking_headroom_tokens: 0,
                thinking_level: String::new(),
            },
            read_only: false,
        }
    }

    #[test]
    fn evidence_check_retries_once_without_thinking_and_stops_at_two_asks() {
        let (base_url, bodies) = start_standin_openai_server(4, |_idx, _body| {
            Some(
                serde_json::json!({
                    "model": "demo-small",
                    "choices": [{
                        "finish_reason": "length",
                        "message": { "content": "", "reasoning_content": "still thinking..." }
                    }]
                })
                .to_string(),
            )
        });
        let lane = local_test_lane(base_url);
        let input = EvidenceCheckInput {
            title: "Small local check".into(),
            diff_or_artifact: "+fn ok() {}".into(),
            execution_log: "cargo test: ok".into(),
            proposed_message: "Tests passed.".into(),
            run_id: None,
        };

        let verdict = run_evidence_gate_lanes_with_timeout(&[lane], &input, Duration::from_secs(10));
        assert_eq!(verdict.verdict, "BLOCK");
        assert!(!verdict.send_allowed);

        let reqs = bodies.lock().unwrap();
        assert_eq!(reqs.len(), 2, "must make at most 2 asks per lane, got {}", reqs.len());
        let first: Value = serde_json::from_str(&reqs[0]).unwrap();
        let second: Value = serde_json::from_str(&reqs[1]).unwrap();
        assert!(
            first.get("chat_template_kwargs").is_none(),
            "first ask should keep thinking enabled: {first}"
        );
        assert_eq!(
            second["chat_template_kwargs"]["enable_thinking"],
            serde_json::json!(false),
            "second ask must disable thinking: {second}"
        );
    }

    #[test]
    fn evidence_check_honors_overall_timeout_with_plain_message() {
        let (base_url, _bodies) = start_standin_openai_server(2, |_idx, _body| None);
        let lane = local_test_lane(base_url);
        let input = EvidenceCheckInput {
            title: "Hanging check".into(),
            diff_or_artifact: String::new(),
            execution_log: "ok".into(),
            proposed_message: "ok".into(),
            run_id: None,
        };

        let t0 = Instant::now();
        let verdict = run_evidence_gate_lanes_with_timeout(&[lane], &input, Duration::from_secs(1));
        assert!(t0.elapsed() < Duration::from_secs(4), "timed out check took too long: {:?}", t0.elapsed());
        assert_eq!(verdict.verdict, "BLOCK");
        assert!(!verdict.send_allowed);
        assert_eq!(verdict.summary, EVIDENCE_TIMEOUT_NOTE);
        assert!(verdict.hazards.iter().any(|h| h == EVIDENCE_TIMEOUT_NOTE));
    }

    struct FixedClock(u64);
    impl Clock for FixedClock {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn evidence_gate_old_config_runs_small_checks_without_timeout_and_new_config_skips_and_times_out() {
        // Old settings file: no [evidence_gate] section -> small_checks = true, timeout_secs = None, judges = 1.
        let old_cfg = crate::config::load_config_str("").unwrap().evidence_gate;
        assert!(old_cfg.small_checks);
        assert_eq!(old_cfg.timeout_secs, None);
        assert_eq!(old_cfg.judges, 1);

        let (base_url_old, bodies_old) = start_standin_openai_server(4, |_idx, body| {
            let content = if body.contains("Small Check Agent") {
                "CLEAR: no risks found.".to_string()
            } else {
                serde_json::json!({
                    "verdict": "SAFE",
                    "evidence_sufficiency_pct": 96,
                    "send_allowed": true,
                    "risk_score": 5,
                    "hazards": [],
                    "summary": "All three checks passed."
                })
                .to_string()
            };
            Some(
                serde_json::json!({
                    "model": "demo-small",
                    "choices": [{
                        "finish_reason": "stop",
                        "message": { "content": content }
                    }]
                })
                .to_string(),
            )
        });
        let input = EvidenceCheckInput {
            title: "Demo release".into(),
            diff_or_artifact: "+fn safe() {}".into(),
            execution_log: "cargo test: ok".into(),
            proposed_message: "Release ready.".into(),
            run_id: None,
        };
        let clock = FixedClock(1_700_000_000_000);
        let v_old = run_evidence_gate_lanes_with_config_and_clock(
            &[local_test_lane(base_url_old)],
            &old_cfg,
            &input,
            &clock,
        );
        assert_eq!(v_old.verdict, "SAFE");
        assert!(v_old.send_allowed);
        assert_eq!(v_old.duration_ms, 0);
        assert_eq!(v_old.small_checks.len(), 3, "old config must run 2 small checks + secret scan");
        assert_eq!(bodies_old.lock().unwrap().len(), 3, "2 FastTool small checks + 1 judge");

        // New settings file: [evidence_gate] with small_checks = false and timeout_secs = 1.
        let new_cfg = crate::config::load_config_str(
            "[evidence_gate]\njudges = 1\ntimeout_secs = 1\nsmall_checks = false\n",
        )
        .unwrap()
        .evidence_gate;
        let (base_url_new, _bodies_new) = start_standin_openai_server(2, |_idx, _body| None);
        let v_timeout = run_evidence_gate_lanes_with_config_and_clock(
            &[local_test_lane(base_url_new)],
            &new_cfg,
            &input,
            &clock,
        );
        assert_eq!(v_timeout.verdict, "BLOCK");
        assert!(!v_timeout.send_allowed);
        assert_eq!(v_timeout.small_checks.len(), 1, "new config skips LLM small checks");
        assert!(
            v_timeout.summary.contains("judge did not answer within 1 seconds"),
            "timeout summary must state judge did not answer: {}",
            v_timeout.summary
        );
    }

    #[test]
    fn evidence_gate_timeout_reason_differs_from_weak_evidence_reason_and_supports_multiple_judges() {
        let cfg = EvidenceGateConfig {
            judges: 2,
            timeout_secs: Some(10),
            small_checks: false,
        };
        let (base_url, bodies) = start_standin_openai_server(3, |idx, _body| {
            let content = if idx == 0 {
                serde_json::json!({
                    "verdict": "SAFE",
                    "evidence_sufficiency_pct": 95,
                    "send_allowed": true,
                    "risk_score": 5,
                    "hazards": [],
                    "summary": "Judge 1 passed."
                })
                .to_string()
            } else {
                serde_json::json!({
                    "verdict": "SAFE",
                    "evidence_sufficiency_pct": 60,
                    "send_allowed": false,
                    "risk_score": 40,
                    "hazards": [],
                    "summary": "Judge 2 saw missing proof."
                })
                .to_string()
            };
            Some(
                serde_json::json!({
                    "model": "demo-small",
                    "choices": [{
                        "finish_reason": "stop",
                        "message": { "content": content }
                    }]
                })
                .to_string(),
            )
        });
        let input = EvidenceCheckInput {
            title: "Weak proof".into(),
            diff_or_artifact: "+fn x() {}".into(),
            execution_log: "skipped".into(),
            proposed_message: "All verified.".into(),
            run_id: None,
        };
        let clock = FixedClock(1_700_000_000_000);
        let v_weak = run_evidence_gate_lanes_with_config_and_clock(
            &[local_test_lane(base_url)],
            &cfg,
            &input,
            &clock,
        );
        assert_eq!(bodies.lock().unwrap().len(), 2, "must call both judges");
        assert_eq!(v_weak.verdict, "WARN");
        assert!(!v_weak.send_allowed);
        assert_eq!(v_weak.evidence_sufficiency_pct, 60);
        let weak_reason = v_weak.hazards.join(" ");
        let timeout_reason = evidence_timeout_note(Duration::from_secs(60));
        assert!(
            weak_reason.contains("evidence too weak"),
            "expected weak-evidence reason, got: {weak_reason}"
        );
        assert_ne!(weak_reason, timeout_reason);
        assert!(!weak_reason.contains("did not answer"));
    }

    #[test]
    fn evidence_gate_prompts_contain_no_company_specific_flag_names() {
        let prompts = [
            CHECK_CODE_FLAG_SYS,
            CHECK_CLAIM_SYS,
            FINAL_JUDGE_SYS,
            SINGLE_STAGE_JUDGE_SYS,
        ];
        let forbidden = [
            ["PARTNER", "INVITE", "FLOW", "ENABLED"].join("_"),
            ["SELF", "ONBOARDING", "ENABLED"].join("_"),
            ["SIGNI", "CAT"].concat(),
        ];
        for prompt in prompts {
            let upper = prompt.to_uppercase();
            for flag in &forbidden {
                assert!(
                    !upper.contains(flag.as_str()),
                    "evidence_gate prompt must not contain internal flag name"
                );
            }
        }
        assert!(
            CHECK_CODE_FLAG_SYS.contains("disabled-by-default release feature flags"),
            "code check prompt should retain neutral dark-flag guidance"
        );
        assert!(
            SINGLE_STAGE_JUDGE_SYS.contains("disabled-by-default release feature flags"),
            "single-stage judge prompt should retain neutral dark-flag guidance"
        );
    }
}

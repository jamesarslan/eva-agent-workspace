//! Optional, version-bound replies. The detached worker owns the decision. Its parent
//! reports receipt only after SQLite has committed the normal first worker transition.
use std::cell::Cell;
use std::io::{self, Read, Write};
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::engine::{self, CheckpointData, ResumeOpts, RunSummary};
use crate::registry_db::{InstanceRecord, RegistryDb};

pub const CHANGED: &str = "The request changed. Review the run before replying again.";
pub const NOT_WAITING: &str =
    "Queued, running or paused runs cannot take replies. Check the run before replying again.";
const UNKNOWN: &str = "Reply receipt is uncertain. Check the run before sending another reply.";

pub fn exit_code(message: &str) -> i32 {
    match message {
        CHANGED | NOT_WAITING => 3,
        UNKNOWN => 4,
        _ => 1,
    }
}

/// Events and the status query's window are not part of a decision. Issue the opaque
/// value here, before a client can round the fractional update time.
pub fn revision(rec: &InstanceRecord, cp: &CheckpointData) -> Option<String> {
    if !matches!(rec.status.as_str(), "awaiting_approval" | "needs_input")
        || rec.stage_id == "guardrails"
        || cp.awaiting_guard_approval
        || rec.instance_id != cp.run_id
        || (cp.iteration == 0 && cp.plan_text.is_empty())
    {
        return None;
    }
    Some(fingerprint(rec, &cp.plan_text))
}

/// Other intentional CLI follow-ups (such as a completed run) are never exposed as
/// questions by status. Pin those too, without turning a guard hold into a question.
pub fn follow_up(rec: &InstanceRecord, cp: &CheckpointData) -> Option<String> {
    if rec.instance_id != cp.run_id
        || matches!(rec.status.as_str(), "queued" | "running" | "paused")
        || (matches!(rec.status.as_str(), "awaiting_approval" | "needs_input") && !cp.awaiting_guard_approval)
    {
        return None;
    }
    Some(fingerprint(rec, &cp.plan_text))
}

fn fingerprint(rec: &InstanceRecord, plan: &str) -> String {
    let mut digest = Sha256::new();
    for field in [
        json!(rec.instance_id),
        json!(rec.status),
        json!(rec.stage_id),
        rec.updated_at_text
            .as_ref()
            .map_or_else(|| json!(rec.updated_at), |s| json!(s)),
        json!(rec.checkpoint_json),
        json!(plan),
    ] {
        digest.update(field.to_string().as_bytes());
        digest.update([0]);
    }
    format!("{:x}", digest.finalize())
}

pub struct Request {
    pub follow_up: bool,
    revision: String,
    report_claim: Cell<bool>,
}

impl Request {
    pub fn new(revision: String, report_claim: bool) -> Self {
        Self {
            follow_up: false,
            revision,
            report_claim: Cell::new(report_claim),
        }
    }

    pub fn follow_up(revision: String, report_claim: bool) -> Self {
        Self {
            follow_up: true,
            ..Self::new(revision, report_claim)
        }
    }

    // Only the first transition matters here. An error after acceptance is an outcome of
    // the work, never a refusal of the request. A lost pipe cannot undo a committed claim.
    fn report(&self, message: &[u8; 8]) {
        if self.report_claim.replace(false) {
            let mut out = io::stdout().lock();
            let _ = out.write_all(message).and_then(|_| out.flush());
        }
    }

    pub fn review(&self, id: &str, rec: &InstanceRecord, cp: &CheckpointData) -> Result<InstanceRecord, String> {
        let current = if self.follow_up {
            follow_up(rec, cp)
        } else {
            revision(rec, cp)
        };
        if id != rec.instance_id || current.as_ref() != Some(&self.revision) {
            return Err(CHANGED.into());
        }
        Ok(rec.clone())
    }

    pub fn claim(&self, db: &RegistryDb, before: &InstanceRecord, next: &InstanceRecord) -> Result<(), String> {
        if !db.claim_reply(before, next)? {
            return Err(CHANGED.into());
        }
        self.report(b"accepted");
        Ok(())
    }

    pub fn send(&self, id: &str, execute: bool, text: &str, detached: bool) -> Result<Option<RunSummary>, String> {
        if detached {
            let mut args = vec![
                "reply".into(),
                id.into(),
                if self.follow_up {
                    "--follow-up-revision"
                } else {
                    "--expected-reply-revision"
                }
                .into(),
                self.revision.clone(),
                "--fg".into(),
                "--report-claim".into(),
            ];
            if execute {
                args.push("--execute".into());
            }
            args.extend(["--".into(), text.into()]);
            let mut child = engine::detached_command(&args)?
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Could not start the reply worker: {e}"))?;
            confirm(child.stdout.take().ok_or(UNKNOWN)?, Duration::from_secs(8))?;
            println!("Reply accepted for `{id}` in the background. Check progress with `wb status {id}`.");
            return Ok(None);
        }
        let worker = self.report_claim.get();
        let result = engine::resume_inner(id, execute, false, Some(text), ResumeOpts::default(), Some(self));
        if worker {
            if let Err(e) = &result {
                self.report(if e == CHANGED { b"changed!" } else { b"refused!" });
            }
            // This child's stdout is used only for the receipt, never the worker output.
            result.map(|_| None)
        } else {
            result.map(Some)
        }
    }
}

fn confirm(mut pipe: impl Read + Send + 'static, limit: Duration) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let mut bytes = [0; 8];
            if pipe.read_exact(&mut bytes).is_ok() {
                let _ = tx.send(bytes);
            }
        })
        .map_err(|_| UNKNOWN)?;
    match rx.recv_timeout(limit).as_ref() {
        Ok(b"accepted") => Ok(()),
        Ok(b"changed!") => Err(CHANGED.into()),
        Ok(b"refused!") => Err("The worker refused this request. Review the run on the host.".into()),
        _ => Err(UNKNOWN.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_reply_needs_a_complete_receipt_and_bounds_the_wait() {
        let limit = Duration::from_secs(2);
        assert!(confirm(b"accepted".as_slice(), limit).is_ok());
        assert_eq!(exit_code(&confirm(b"changed!".as_slice(), limit).unwrap_err()), 3);
        assert_eq!(exit_code(&confirm(b"refused!".as_slice(), limit).unwrap_err()), 1);
        for bytes in [b"".as_slice(), b"accept", b"unrelated output"] {
            assert_eq!(exit_code(&confirm(bytes, limit).unwrap_err()), 4);
        }
        let (reader, writer) = io::pipe().unwrap();
        assert_eq!(confirm(reader, Duration::from_millis(10)).unwrap_err(), UNKNOWN);
        drop(writer);
    }
}

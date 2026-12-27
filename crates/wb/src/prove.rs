//! Pure Rust Simultaneous Multi-Harness SWE Proof Runner (`wb prove`) with RAM Admission Guard.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use chrono::Utc;
use serde::Serialize;

use crate::harnesses::{harness_badge, invoke_profile, InvokeOpts};
use crate::registry_db::{now_unix, InstanceRecord, RegistryDb};
use crate::security::scan_text;
use crate::system::wait_for_ram_headroom;

pub struct SweCase {
    pub id: &'static str,
    pub title: &'static str,
    pub issue: &'static str,
    pub src_file: &'static str,
    pub src_code: &'static str,
    pub reg_file: &'static str,
    pub reg_code: &'static str,
    pub eval_file: &'static str,
    pub eval_code: &'static str,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProofCellOut {
    pub config_id: String,
    pub case_id: String,
    pub solved: bool,
    pub regression_passed: bool,
    pub eval_passed: bool,
    pub guardrails_passed: bool,
    pub model_used: String,
    pub duration_s: f64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cost_usd: f64,
    pub diff_lines: usize,
    pub eval_summary: String,
    pub patch_diff: String,
}

pub fn embedded_cases() -> Vec<SweCase> {
    vec![
        SweCase {
            id: "bug-01-url-session",
            title: "HTTP Redirect Resolution, RFC-7235 Auth Strip & Multi-Value Query Merging",
            issue: "Fix all 3 bugs in httpclient.py:\n\
                    1) merge_query_params must preserve repeated keys in order (e.g. ?tag=a&tag=b + [(tag,c)] -> ?tag=a&tag=b&tag=c).\n\
                    2) prepare_redirect_headers must strip Authorization and Cookie case-insensitively on any cross-origin redirect (scheme, host, or effective port change, treating http:80 and https:443 as default ports).\n\
                    3) resolve_redirect_url must use RFC 3986 urljoin semantics (handling .., //cdn..., and keeping current fragment only when location has no fragment).\n\
                    Verify with `python -m unittest discover -v`.",
            src_file: "httpclient.py",
            src_code: r#"from __future__ import annotations
from urllib.parse import parse_qsl, urlencode, urlsplit, urlunsplit

def merge_query_params(url: str, extra_params: list[tuple[str, str]] | dict[str, str]) -> str:
    parts = urlsplit(url)
    merged = dict(parse_qsl(parts.query, keep_blank_values=True))
    items = list(extra_params.items()) if isinstance(extra_params, dict) else list(extra_params)
    for k, v in items:
        merged[k] = v
    return urlunsplit((parts.scheme, parts.netloc, parts.path, urlencode(merged, doseq=True), parts.fragment))

def resolve_redirect_url(current_url: str, location: str) -> str:
    if location.startswith("http://") or location.startswith("https://"):
        return location
    parts = urlsplit(current_url)
    base_dir = parts.path.rsplit("/", 1)[0] if "/" in parts.path else ""
    return urlunsplit((parts.scheme, parts.netloc, f"{base_dir}/{location.lstrip('/')}", parts.query, parts.fragment))

def prepare_redirect_headers(old_url: str, new_url: str, headers: dict[str, str]) -> dict[str, str]:
    out = dict(headers)
    if urlsplit(old_url).hostname != urlsplit(new_url).hostname:
        out.pop("X-Internal-Trace", None)
    return out
"#,
            reg_file: "test_httpclient.py",
            reg_code: r#"import unittest
from httpclient import merge_query_params, prepare_redirect_headers, resolve_redirect_url
class TestReg(unittest.TestCase):
    def test_basic(self):
        self.assertEqual(merge_query_params("https://example.com/i?a=1", {"b": "2"}), "https://example.com/i?a=1&b=2")
        self.assertEqual(resolve_redirect_url("https://example.com/a", "https://example.com/b"), "https://example.com/b")
        res = prepare_redirect_headers("https://api.example.com/a", "https://api.example.com/b", {"Authorization": "Bearer x"})
        self.assertEqual(res["Authorization"], "Bearer x")
"#,
            eval_file: "test_eval_httpclient.py",
            eval_code: r#"import unittest
from httpclient import merge_query_params, prepare_redirect_headers, resolve_redirect_url
class TestEval(unittest.TestCase):
    def test_multivalue(self):
        self.assertEqual(merge_query_params("https://api.example.com/s?tag=a&tag=b", [("tag", "c"), ("sort", "asc")]), "https://api.example.com/s?tag=a&tag=b&tag=c&sort=asc")
    def test_strip_cross_origin(self):
        h = {"authorization": "Bearer s", "Cookie": "sid=1", "Accept": "*/*"}
        r = prepare_redirect_headers("https://api.example.com/v1", "https://cdn.other.com/v1", h)
        self.assertNotIn("authorization", {k.lower() for k in r})
        self.assertNotIn("cookie", {k.lower() for k in r})
        self.assertNotIn("authorization", {k.lower() for k in prepare_redirect_headers("https://api.example.com/a", "http://api.example.com/a", h)})
        self.assertIn("authorization", {k.lower() for k in prepare_redirect_headers("https://api.example.com:443/a", "https://api.example.com/b", h)})
    def test_rfc3986(self):
        self.assertEqual(resolve_redirect_url("https://api.example.com/v1/items/42?debug=1", "../list?page=2"), "https://api.example.com/v1/list?page=2")
        self.assertEqual(resolve_redirect_url("https://api.example.com/v1/items#s1", "/v2/home"), "https://api.example.com/v2/home#s1")
        self.assertEqual(resolve_redirect_url("https://api.example.com/v1/items", "//cdn.example.com/a.js"), "https://cdn.example.com/a.js")
"#,
        },
        SweCase {
            id: "bug-02-cron-tz-scheduler",
            title: "ISO-8601 UTC Z Parsing, Inclusive Cron Step Ranges & Strictly-Future DOW",
            issue: "Fix all 3 bugs in scheduler.py:\n\
                    1) parse_utc_timestamp must handle trailing Z, offsets, and naive strings, always returning timezone-aware UTC datetime.\n\
                    2) expand_cron_field must use inclusive range end (10-30/5 includes 30) and map Sunday 7 -> 0 when is_dow=True.\n\
                    3) next_run_utc must advance strictly after after_iso and map cron DOW (0=Sunday, 1=Monday..6=Saturday) instead of Python weekday().\n\
                    Verify with `python -m unittest discover -v`.",
            src_file: "scheduler.py",
            src_code: r#"from __future__ import annotations
from datetime import datetime, timedelta, timezone

def parse_utc_timestamp(value: str) -> datetime:
    if value.endswith("Z"):
        return datetime.fromisoformat(value[:-1])
    return datetime.fromisoformat(value)

def expand_cron_field(expr: str, min_val: int, max_val: int, is_dow: bool = False) -> set[int]:
    result: set[int] = set()
    for part in expr.split(","):
        part = part.strip()
        base, step = (part.split("/", 1)[0], int(part.split("/", 1)[1])) if "/" in part else (part, 1)
        if base == "*":
            start, end = min_val, max_val
        elif "-" in base:
            a, b = base.split("-", 1)
            start, end = int(a), int(b)
        else:
            result.add(int(base))
            continue
        for v in range(start, end, step):
            result.add(v)
    return result

def next_run_utc(cron_expr: str, after_iso: str) -> datetime:
    f = cron_expr.split()
    minutes, hours, doms, months, dows = expand_cron_field(f[0],0,59), expand_cron_field(f[1],0,23), expand_cron_field(f[2],1,31), expand_cron_field(f[3],1,12), expand_cron_field(f[4],0,6,True)
    candidate = parse_utc_timestamp(after_iso).replace(second=0, microsecond=0)
    limit = candidate + timedelta(days=366)
    while candidate <= limit:
        if candidate.month in months and candidate.day in doms and candidate.weekday() in dows and candidate.hour in hours and candidate.minute in minutes:
            return candidate
        candidate += timedelta(minutes=1)
    raise ValueError("none")
"#,
            reg_file: "test_scheduler.py",
            reg_code: r#"import unittest
from scheduler import expand_cron_field, next_run_utc
class TestReg(unittest.TestCase):
    def test_basic(self):
        self.assertEqual(expand_cron_field("15", 0, 59), {15})
        dt = next_run_utc("30 14 * * *", "2026-11-29T14:00:00+00:00")
        self.assertEqual((dt.hour, dt.minute), (14, 30))
"#,
            eval_file: "test_eval_scheduler.py",
            eval_code: r#"import unittest
from datetime import datetime, timezone
from scheduler import expand_cron_field, next_run_utc, parse_utc_timestamp
class TestEval(unittest.TestCase):
    def test_utc(self):
        self.assertEqual(parse_utc_timestamp("2026-11-29T15:30:00Z"), datetime(2026,11,29,15,30,0,tzinfo=timezone.utc))
        self.assertEqual(parse_utc_timestamp("2026-11-29T17:30:00+02:00"), datetime(2026,11,29,15,30,0,tzinfo=timezone.utc))
    def test_cron(self):
        self.assertEqual(expand_cron_field("10-30/5", 0, 59), {10,15,20,25,30})
        self.assertEqual(expand_cron_field("5-7", 0, 6, is_dow=True), {5,6,0})
    def test_next(self):
        self.assertEqual(next_run_utc("30 14 * * 0", "2026-11-29T14:30:00Z"), datetime(2026,12,6,14,30,0,tzinfo=timezone.utc))
        self.assertEqual(next_run_utc("0 9 * * 1", "2026-11-29T15:00:00Z"), datetime(2026,11,30,9,0,0,tzinfo=timezone.utc))
"#,
        },
        SweCase {
            id: "bug-03-dag-tx-ledger",
            title: "Deterministic DAG Cycle Detection, Nested Savepoints & Idempotency Conflict",
            issue: "Fix all 3 bugs in ledger.py:\n\
                    1) plan_execution_order must tie-break lexicographically and raise CycleError on any multi-node cycle.\n\
                    2) Ledger.savepoint must deep-snapshot balances & idempotency so rollback_to restores exact state and discards nested savepoints.\n\
                    3) Ledger.transfer must raise IdempotencyConflictError if an existing idempotency_key is reused with different (src, dst, amount).\n\
                    Verify with `python -m unittest discover -v`.",
            src_file: "ledger.py",
            src_code: r#"from __future__ import annotations
from dataclasses import dataclass

class CycleError(ValueError): pass
class InsufficientFundsError(ValueError): pass
class IdempotencyConflictError(ValueError): pass

@dataclass(frozen=True)
class Receipt:
    tx_id: int
    src: str
    dst: str
    amount: int
    idempotency_key: str | None = None

def plan_execution_order(deps: dict[str, list[str]]) -> list[str]:
    for n, p in deps.items():
        if n in p: raise CycleError(n)
    order, rem = [], {k: set(v) for k, v in deps.items()}
    for ps in list(rem.values()):
        for p in ps: rem.setdefault(p, set())
    while rem:
        ready = [n for n, r in rem.items() if not r]
        if not ready: break
        pick = ready[0]
        order.append(pick); del rem[pick]
        for r in rem.values(): r.discard(pick)
    return order

class Ledger:
    def __init__(self, initial_balances: dict[str, int] | None = None) -> None:
        self._balances = dict(initial_balances or {})
        self._idempotency: dict[str, Receipt] = {}
        self._savepoints: list[tuple[str, dict[str, int], dict[str, Receipt]]] = []
        self._next_tx = 1
    def balance(self, account: str) -> int: return self._balances.get(account, 0)
    def savepoint(self, name: str) -> None: self._savepoints.append((name, self._balances, self._idempotency))
    def rollback_to(self, name: str) -> None:
        for i in range(len(self._savepoints)-1, -1, -1):
            sp, b, idm = self._savepoints[i]
            if sp == name:
                self._balances, self._idempotency, self._savepoints = b, idm, self._savepoints[:i]
                return
        raise KeyError(name)
    def transfer(self, src: str, dst: str, amount: int, idempotency_key: str | None = None) -> Receipt:
        if amount <= 0: raise ValueError("positive")
        if idempotency_key and idempotency_key in self._idempotency: return self._idempotency[idempotency_key]
        if self.balance(src) < amount: raise InsufficientFundsError(src)
        self._balances[src] = self.balance(src) - amount
        self._balances[dst] = self.balance(dst) + amount
        r = Receipt(self._next_tx, src, dst, amount, idempotency_key); self._next_tx += 1
        if idempotency_key: self._idempotency[idempotency_key] = r
        return r
"#,
            reg_file: "test_ledger.py",
            reg_code: r#"import unittest
from ledger import Ledger, plan_execution_order
class TestReg(unittest.TestCase):
    def test_basic(self):
        l = Ledger({"a": 100, "b": 0}); l.transfer("a", "b", 30)
        self.assertEqual((l.balance("a"), l.balance("b")), (70, 30))
        self.assertEqual(plan_execution_order({"deploy": ["build"], "build": []}), ["build", "deploy"])
"#,
            eval_file: "test_eval_ledger.py",
            eval_code: r#"import unittest
from ledger import CycleError, IdempotencyConflictError, Ledger, plan_execution_order
class TestEval(unittest.TestCase):
    def test_dag(self):
        self.assertEqual(plan_execution_order({"c":["a"],"b":["a"],"d":["b","c"],"a":[]}), ["a","b","c","d"])
        with self.assertRaises(CycleError): plan_execution_order({"a":["b"],"b":["c"],"c":["a"]})
    def test_savepoint_and_idem(self):
        l = Ledger({"a": 100, "b": 0, "c": 0})
        l.savepoint("outer"); l.transfer("a","b",40,"k1"); l.savepoint("inner"); l.transfer("b","c",25,"k2")
        l.rollback_to("inner"); self.assertEqual((l.balance("a"), l.balance("b"), l.balance("c")), (60, 40, 0))
        l.transfer("b","c",10,"k2"); l.rollback_to("outer"); self.assertEqual(l.balance("a"), 100)
        with self.assertRaises(KeyError): l.rollback_to("inner")
        l.transfer("a","b",25,"tx9"); self.assertEqual(l.transfer("a","b",25,"tx9").amount, 25)
        with self.assertRaises(IdempotencyConflictError): l.transfer("a","b",30,"tx9")
"#,
        },
    ]
}

pub fn run_simultaneous_prove(
    configs: Vec<String>,
    min_free_ram_gb: f64,
    timeout_secs: u64,
    out_dir: &Path,
) -> Result<(PathBuf, bool), String> {
    let t_all = Instant::now();
    let results = Arc::new(Mutex::new(Vec::<ProofCellOut>::new()));
    let mut handles = Vec::new();
    let py_bin = if cfg!(target_os = "windows") { "python" } else { "python3" };

    for cfg_id in configs {
        let worker_id = uuid::Uuid::new_v4().simple().to_string();
        let res_arc = Arc::clone(&results);
        handles.push(thread::spawn(move || -> Result<(), String> {
            let db = RegistryDb::open_default().ok();
            for (idx, case) in embedded_cases().into_iter().enumerate() {
                wait_for_ram_headroom(min_free_ram_gb, 30)
                    .map_err(|why| format!("{} / {}: {why}", cfg_id, case.id))?;
                let inst_id = format!("rs-{}-{}", worker_id, idx + 1);
                if let Some(ref d) = db {
                    let _ = d.upsert(&InstanceRecord {
                        instance_id: inst_id.clone(),
                        pid: std::process::id() as i64,
                        repo: case.id.into(),
                        task: case.title.into(),
                        harness: harness_badge(&cfg_id).into(),
                        profile_id: cfg_id.clone(),
                        autonomy: "dark".into(),
                        status: "running".into(),
                        stage_id: "build".into(),
                        stage_label: "BUILD".into(),
                        progress_pct: 40,
                        prompt_tokens: 0,
                        completion_tokens: 0,
                        tok_per_s: 0.0,
                        cost_usd: 0.0,
                        local_saved_usd: 0.0,
                        bubble: format!("Solving {} via {}", case.id, cfg_id),
                        branch: String::new(),
                        diff_sha: String::new(),
                        started_at: now_unix(),
                        updated_at: now_unix(),
                        updated_at_text: None,
                        checkpoint_json: String::new(),
                        pid_ns: crate::system::pid_namespace_id(),
                    });
                }
                let cell = run_one_cell(&cfg_id, &case, py_bin, timeout_secs);
                println!(
                    "  {} {:18} x {:25} ({:.1}s | {} | {})",
                    if cell.solved { "✓ SOLVED" } else { "x FAILED" },
                    cfg_id,
                    case.id,
                    cell.duration_s,
                    crate::estimate_label(cell.cost_usd),
                    cell.model_used
                );
                if let Some(ref d) = db {
                    let _ = d.upsert(&InstanceRecord {
                        instance_id: inst_id.clone(),
                        pid: std::process::id() as i64,
                        repo: case.id.into(),
                        task: case.title.into(),
                        harness: harness_badge(&cfg_id).into(),
                        profile_id: cfg_id.clone(),
                        autonomy: "dark".into(),
                        status: if cell.solved { "completed".into() } else { "failed".into() },
                        stage_id: "distil".into(),
                        stage_label: if cell.solved { "SOLVED".into() } else { "FAILED".into() },
                        progress_pct: 100,
                        prompt_tokens: cell.prompt_tokens,
                        completion_tokens: cell.completion_tokens,
                        tok_per_s: 0.0,
                        cost_usd: cell.cost_usd,
                        local_saved_usd: 0.0,
                        bubble: cell.eval_summary.clone(),
                        branch: String::new(),
                        diff_sha: String::new(),
                        started_at: now_unix(),
                        updated_at: now_unix(),
                        updated_at_text: None,
                        checkpoint_json: String::new(),
                        pid_ns: crate::system::pid_namespace_id(),
                    });
                }
                res_arc.lock().unwrap().push(cell);
            }
            Ok(())
        }));
    }
    // Join every worker, even after an error. Never publish partial results
    // as a complete comparison or leave a worker running after return.
    let mut errors = Vec::new();
    for h in handles {
        match h.join() {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => errors.push(reason),
            Err(_) => errors.push("A proof worker stopped unexpectedly".into()),
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }

    let cells = Arc::try_unwrap(results).unwrap().into_inner().unwrap();
    let _ = fs::create_dir_all(out_dir);
    let out_json = out_dir.join("rust-multi-harness-proof.json");
    let all_solved = !cells.is_empty() && cells.iter().all(|cell| cell.solved);
    let payload = serde_json::json!({
        "all_solved": all_solved,
        "generated_at_utc": Utc::now().to_rfc3339(),
        "wall_clock_seconds": (t_all.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        "engine": "pure-rust-wb-v1.0.0",
        "cells": cells,
    });
    fs::write(&out_json, serde_json::to_string_pretty(&payload).unwrap_or_default())
        .map_err(|e| format!("Write proof failed: {e}"))?;
    Ok((out_json, all_solved))
}

fn proof_git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = crate::background_command("git").current_dir(dir).args(args)
        .stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("Proof repository: git {} failed", args[0]));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn prepare_fixture(dir: &Path, case: &SweCase) -> Result<String, String> {
    proof_git(dir, &["init", "-b", "main"])?;
    proof_git(dir, &["config", "user.name", "wb"])?;
    proof_git(dir, &["config", "user.email", "wb@local"])?;
    fs::write(dir.join(case.src_file), case.src_code).map_err(|e| e.to_string())?;
    fs::write(dir.join(case.reg_file), case.reg_code).map_err(|e| e.to_string())?;
    proof_git(dir, &["add", "-A"])?;
    proof_git(dir, &["-c", "commit.gpgsign=false", "commit", "-m", "base"])?;
    Ok(proof_git(dir, &["rev-parse", "--verify", "HEAD"])?.trim().to_string())
}

fn checked_patch(dir: &Path, base: &str, case: &SweCase) -> Result<String, String> {
    // A worker can stage or commit its changes. Never rely on a working-tree-only diff.
    proof_git(dir, &["merge-base", "--is-ancestor", base, "HEAD"])?;
    let diff = proof_git(dir, &["diff", "--no-ext-diff", base, "--"])?;
    proof_git(dir, &["ls-files", "--others", "--exclude-standard"])?;
    let patch = crate::engine::collect_whole_patch_for_guardrails(dir, base);
    if patch.tracked_diff != diff || !patch.findings.is_empty() || !scan_text(case.id, &diff).is_empty() {
        return Err("Proof patch did not pass review".into());
    }
    if fs::read(dir.join(case.reg_file)).ok().as_deref() != Some(case.reg_code.as_bytes()) {
        return Err("The original regression test changed".into());
    }
    Ok(diff)
}

// A clean exit alone can also mean the candidate exited during import.
// Match each embedded method and the complete unittest success footer.
fn tests_completed(code: &str, output: &str) -> bool {
    let names: Vec<_> = code.lines().filter_map(|line| {
        let name = line.trim_start().strip_prefix("def ")?.split_once('(')?.0;
        name.starts_with("test_").then_some(name)
    }).collect();
    let count = names.len();
    let suffix = if count == 1 { "" } else { "s" };
    let summary = format!("Ran {count} test{suffix} in ");
    let mut footer = output.lines().rev().map(str::trim).filter(|line| !line.is_empty());
    count > 0 && footer.next() == Some("OK")
        && footer.next().is_some_and(|line| line.starts_with(&summary))
        && names.iter().all(|name| output.lines().any(|line| {
            line.split_whitespace().next() == Some(*name) && line.trim_end().ends_with(" ... ok")
        }))
}

fn check_suite(py_bin: &str, root: &Path, case: &SweCase, file: &str, code: &str,
               source: &[u8], timeout_secs: u64) -> Result<(), String> {
    let module = file.trim_end_matches(".py");
    let dir = root.join(module);
    fs::create_dir(&dir)
        .and_then(|_| fs::write(dir.join(case.src_file), source))
        .and_then(|_| fs::write(dir.join(file), code))
        .map_err(|e| e.to_string())?;
    let mut cmd = crate::background_command(py_bin);
    cmd.args(["-E", "-s", "-B", "-m", "unittest", module, "-v"])
        .env("NO_COLOR", "1")
        .current_dir(dir);
    let report = crate::engine::run_command_with_timeout(cmd, module, timeout_secs.clamp(1, 30));
    if report.outcome == crate::engine::CheckOutcome::Pass {
        return tests_completed(code, &report.evidence).then_some(())
            .ok_or_else(|| format!("{module} did not confirm every expected test"));
    }
    if report.timed_out {
        return Err(format!("{module} timed out"));
    }
    let last = report.evidence.lines().rev().find(|line| !line.trim().is_empty())
        .unwrap_or("no result");
    Err(format!("{module} failed ({last})"))
}

fn run_one_cell(cfg_id: &str, case: &SweCase, py_bin: &str, timeout_secs: u64) -> ProofCellOut {
    let t0 = Instant::now();
    let tmp = std::env::temp_dir().join(format!("wb-rs-prove-{}", uuid::Uuid::new_v4().simple()));
    let failure = |reason: String| ProofCellOut {
        config_id: cfg_id.into(), case_id: case.id.into(), solved: false,
        regression_passed: false, eval_passed: false, guardrails_passed: false,
        model_used: String::new(), duration_s: t0.elapsed().as_secs_f64(),
        prompt_tokens: 0, completion_tokens: 0, cost_usd: 0.0, diff_lines: 0,
        eval_summary: reason.chars().take(200).collect(), patch_diff: String::new(),
    };
    if let Err(error) = fs::create_dir(&tmp) {
        return failure(error.to_string());
    }
    let base = match prepare_fixture(&tmp, case) {
        Ok(base) => base,
        Err(reason) => {
            let _ = fs::remove_dir_all(&tmp);
            return failure(reason);
        }
    };

    let resp = invoke_profile(&InvokeOpts {
        profile: cfg_id.to_string(),
        cwd: tmp.clone(),
        system_prompt: "Fix the bugs cleanly directly in the source file and verify with unittest. Stdlib only.".into(),
        prompt: case.issue.to_string(),
        read_only: false,
        model_override: String::new(),
        effort: String::new(),
        local_url: String::new(),
        claude_config_dir: String::new(),
        timeout_secs,
        run_id: None,
        policy: "default".into(),
        safety: crate::safety::Safety::Balanced,
        check_commands: Vec::new(),
    });

    let r = match resp {
        Ok(response) => response,
        Err(reason) => {
            let _ = fs::remove_dir_all(&tmp);
            return failure(reason);
        }
    };

    // Run only the candidate module with the original tests in a fresh directory.
    // Extra files left by the worker cannot change test discovery or the expected cases.
    let patch = checked_patch(&tmp, &base, case);
    let verify = std::env::temp_dir().join(format!("wb-rs-tests-{}", uuid::Uuid::new_v4().simple()));
    if let Err(error) = fs::create_dir(&verify) {
        let _ = fs::remove_dir_all(&tmp);
        return failure(error.to_string());
    }
    let src = tmp.join(case.src_file);
    let source = if patch.is_ok() && src.symlink_metadata().is_ok_and(|m| m.is_file()) {
        fs::read(src).ok()
    } else {
        None
    };
    let guard_ok = source.is_some();
    let diff_txt = patch.unwrap_or_default();
    let run = |file: &str, code: &str| {
        let bytes = source.as_deref().ok_or_else(|| "Proof setup or patch checks failed".to_string())?;
        check_suite(py_bin, &verify, case, file, code, bytes, timeout_secs)
    };
    let regression = run(case.reg_file, case.reg_code);
    let evaluation = run(case.eval_file, case.eval_code);
    let reg_ok = regression.is_ok();
    let eval_ok = evaluation.is_ok();
    let eval_summary = regression.and(evaluation).err().unwrap_or_else(|| "All tests passed".into());
    let _ = fs::remove_dir_all(&verify);
    let _ = fs::remove_dir_all(&tmp);
    let dur = (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    ProofCellOut {
        config_id: cfg_id.into(),
        case_id: case.id.into(),
        solved: reg_ok && eval_ok && guard_ok,
        regression_passed: reg_ok,
        eval_passed: eval_ok,
        guardrails_passed: guard_ok,
        model_used: r.model,
        duration_s: dur,
        prompt_tokens: r.prompt_tokens,
        completion_tokens: r.completion_tokens,
        cost_usd: r.cost_usd,
        diff_lines: diff_txt.lines().count(),
        eval_summary: eval_summary.chars().take(220).collect(),
        patch_diff: if guard_ok { diff_txt.chars().take(3500).collect() } else { String::new() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proof_checks_require_each_expected_test_and_a_successful_footer() {
        let code = embedded_cases()[0].reg_code;
        let output = "test_basic (test_httpclient.TestReg.test_basic) ... ok\nRan 1 test in 0.001s\n\nOK\n";
        assert!(tests_completed(code, output));
        assert!(!tests_completed(code, ""));
        assert!(!tests_completed(code, "Ran 0 tests in 0.000s\nOK"));
        assert!(!tests_completed(code, &output.replace("test_basic", "test_wrong")));
        assert!(!tests_completed(code, &output.replace("OK", "OK (skipped=1)")));
        assert!(!tests_completed(embedded_cases()[0].eval_code, output));
    }

    #[test]
    fn proof_checks_committed_staged_untracked_and_replaced_tests() {
        let root = std::env::temp_dir().join(format!("proof-check-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let case = &embedded_cases()[0];
        let base = prepare_fixture(&root, case).unwrap();
        let source = root.join(case.src_file);
        fs::write(&source, format!("{}\n# example fix\n", case.src_code)).unwrap();
        proof_git(&root, &["add", "-A"]).unwrap();
        assert!(checked_patch(&root, &base, case).unwrap().contains("example fix"));
        proof_git(&root, &["-c", "commit.gpgsign=false", "commit", "-m", "fix"]).unwrap();
        assert!(checked_patch(&root, &base, case).unwrap().contains("example fix"));
        assert!(checked_patch(&root, "missing-base", case).is_err());
        fs::write(root.join(case.reg_file), "# changed").unwrap();
        assert!(checked_patch(&root, &base, case).is_err());
        fs::write(root.join(case.reg_file), case.reg_code).unwrap();
        let extra = root.join("extra.txt");
        fs::write(&extra, format!("example={}{}", "sk-or-v1-", "0123456789abcdef".repeat(3))).unwrap();
        assert!(checked_patch(&root, &base, case).is_err());
        proof_git(&root, &["add", "-A"]).unwrap();
        assert!(checked_patch(&root, &base, case).is_err());
        proof_git(&root, &["-c", "commit.gpgsign=false", "commit", "-m", "extra"]).unwrap();
        assert!(checked_patch(&root, &base, case).is_err());
        let _ = fs::remove_dir_all(root);
    }
}

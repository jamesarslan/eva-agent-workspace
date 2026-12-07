//! Pure Rust Simultaneous Multi-Harness SWE Proof Runner (`wb prove`) with RAM Admission Guard.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
) -> Result<PathBuf, String> {
    let t_all = Instant::now();
    let results = Arc::new(Mutex::new(Vec::<ProofCellOut>::new()));
    let mut handles = Vec::new();
    let py_bin = if cfg!(target_os = "windows") { "python" } else { "python3" };

    for cfg_id in configs {
        let res_arc = Arc::clone(&results);
        handles.push(thread::spawn(move || {
            let db = RegistryDb::open_default().ok();
            for (idx, case) in embedded_cases().into_iter().enumerate() {
                let _ = wait_for_ram_headroom(min_free_ram_gb, 30);
                let inst_id = format!("rs-{}-{}", &cfg_id[..cfg_id.len().min(7)], idx + 1);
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
                        checkpoint_json: String::new(),
                        pid_ns: crate::system::pid_namespace_id(),
                    });
                }
                let cell = run_one_cell(&cfg_id, &case, py_bin, timeout_secs);
                println!(
                    "  {} {:18} x {:25} ({:.1}s | ${:.4} | {})",
                    if cell.solved { "✓ SOLVED" } else { "x FAILED" },
                    cfg_id,
                    case.id,
                    cell.duration_s,
                    cell.cost_usd,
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
                        checkpoint_json: String::new(),
                        pid_ns: crate::system::pid_namespace_id(),
                    });
                }
                res_arc.lock().unwrap().push(cell);
            }
        }));
    }
    for h in handles {
        let _ = h.join();
    }

    let cells = Arc::try_unwrap(results).unwrap().into_inner().unwrap();
    let _ = fs::create_dir_all(out_dir);
    let out_json = out_dir.join("rust-multi-harness-proof.json");
    let payload = serde_json::json!({
        "generated_at_utc": Utc::now().to_rfc3339(),
        "wall_clock_seconds": (t_all.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        "engine": "pure-rust-wb-v1.0.0",
        "cells": cells,
    });
    fs::write(&out_json, serde_json::to_string_pretty(&payload).unwrap_or_default())
        .map_err(|e| format!("Write proof failed: {e}"))?;
    Ok(out_json)
}

fn run_one_cell(cfg_id: &str, case: &SweCase, py_bin: &str, timeout_secs: u64) -> ProofCellOut {
    let t0 = Instant::now();
    let tmp = std::env::temp_dir().join(format!("wb-rs-prove-{}-{}", cfg_id, uuid::Uuid::new_v4().simple()));
    let _ = fs::create_dir_all(&tmp);
    let _ = Command::new("git").args(["init", "-b", "main", &tmp.to_string_lossy()]).output();
    let _ = Command::new("git").args(["-C", &tmp.to_string_lossy(), "config", "user.name", "wb"]).output();
    let _ = Command::new("git").args(["-C", &tmp.to_string_lossy(), "config", "user.email", "wb@local"]).output();
    let _ = fs::write(tmp.join(case.src_file), case.src_code);
    let _ = fs::write(tmp.join(case.reg_file), case.reg_code);
    let _ = Command::new("git").args(["-C", &tmp.to_string_lossy(), "add", "-A"]).output();
    let _ = Command::new("git").args(["-C", &tmp.to_string_lossy(), "commit", "-m", "base"]).output();

    let resp = invoke_profile(&InvokeOpts {
        profile: cfg_id.to_string(),
        cwd: tmp.clone(),
        system_prompt: "Fix the bugs cleanly directly in the source file and verify with unittest. Stdlib only.".into(),
        prompt: case.issue.to_string(),
        read_only: false,
        model_override: String::new(),
        local_url: String::new(),
        claude_config_dir: String::new(),
        timeout_secs,
        run_id: None,
        policy: "default".into(),
        safety: crate::safety::Safety::Balanced,
        check_commands: Vec::new(),
    });

    let dur = (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0;
    let Ok(r) = resp else {
        let err = resp.unwrap_err();
        let _ = fs::remove_dir_all(&tmp);
        return ProofCellOut {
            config_id: cfg_id.into(),
            case_id: case.id.into(),
            solved: false,
            regression_passed: false,
            eval_passed: false,
            guardrails_passed: false,
            model_used: String::new(),
            duration_s: dur,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_usd: 0.0,
            diff_lines: 0,
            eval_summary: err.chars().take(200).collect(),
            patch_diff: String::new(),
        };
    };

    let diff_txt = Command::new("git")
        .args(["-C", &tmp.to_string_lossy(), "diff"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let guard_ok = scan_text(case.id, &diff_txt).is_empty();

    let reg_ok = Command::new(py_bin)
        .args(["-m", "unittest", "discover", "-q"])
        .current_dir(&tmp)
        .stdin(Stdio::null())
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let _ = fs::write(tmp.join(case.eval_file), case.eval_code);
    let ev_out = Command::new(py_bin)
        .args(["-m", "unittest", case.eval_file.trim_end_matches(".py"), "-v"])
        .current_dir(&tmp)
        .stdin(Stdio::null())
        .output();
    let (eval_ok, eval_summary) = match ev_out {
        Ok(o) => {
            let combined = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            let tail: String = combined.lines().rev().take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
            (o.status.success(), tail)
        }
        Err(e) => (false, e.to_string()),
    };

    let _ = fs::remove_dir_all(&tmp);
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
        patch_diff: diff_txt.chars().take(3500).collect(),
    }
}

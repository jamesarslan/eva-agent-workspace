//! Shared state, SQLite WAL reader, proof loader, and demo dataset for `wb-ui`.

use std::env;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;

use crate::system::{snapshot_memory, MemorySnapshot};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryFilter {
    All,
    Active,
    Finished,
    Archived,
}

impl HistoryFilter {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::Active,
            Self::Active => Self::Finished,
            Self::Finished => Self::Archived,
            Self::Archived => Self::All,
        }
    }
    pub fn prev(self) -> Self {
        match self {
            Self::All => Self::Archived,
            Self::Active => Self::All,
            Self::Finished => Self::Active,
            Self::Archived => Self::Finished,
        }
    }
    pub fn matches(self, status: &str) -> bool {
        match self {
            Self::All => status != "archived",
            Self::Active => matches!(status, "running" | "awaiting_approval" | "needs_input" | "paused" | "queued"),
            Self::Finished => matches!(status, "completed" | "merged" | "failed" | "rejected" | "stopped"),
            Self::Archived => status == "archived",
        }
    }
}

pub const STAGE_ORDER: [&str; 11] = [
    "intake",
    "spec",
    "critic",
    "spec_review",
    "build",
    "gate",
    "negative_test",
    "review",
    "guardrails",
    "approve",
    "distil",
];

#[derive(Clone, Debug)]
pub struct LiveInstance {
    pub id: String,
    pub raw_id: String,
    pub repo: String,
    pub task: String,
    pub harness: String,
    pub status: String,
    pub stage_id: String,
    pub stage_label: String,
    pub progress_pct: u16,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub tok_per_s: f64,
    pub cost_usd: f64,
    pub local_saved_usd: f64,
    pub bubble: String,
    pub branch: String,
    pub diff_sha: String,
}

#[derive(Clone, Debug)]
pub struct StreamEvent {
    pub instance_id: String,
    pub style: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, Default)]
pub struct ProofPayload {
    #[serde(default)]
    pub generated_at_utc: String,
    #[serde(default)]
    pub wall_clock_seconds: f64,
    #[serde(default)]
    pub scorecard: Vec<ProofScoreRow>,
    #[serde(default)]
    pub cells: Vec<ProofCell>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProofScoreRow {
    pub config_id: String,
    pub label: String,
    pub solved: usize,
    pub total: usize,
    pub pass_rate_pct: f64,
    pub total_duration_s: f64,
    pub total_tokens: i64,
    pub total_cost_usd: f64,
    #[serde(default)]
    pub models_seen: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProofCell {
    pub config_id: String,
    pub case_id: String,
    pub solved: bool,
    pub duration_s: f64,
    pub cost_usd: f64,
    pub diff_lines: usize,
    #[serde(default)]
    pub patch_diff: String,
    #[serde(default)]
    pub eval_summary: String,
}

pub struct App {
    pub tab: usize,
    pub tick: u64,
    pub boot_frames: u8,
    pub demo_mode: bool,
    pub filter: HistoryFilter,
    pub instances: Vec<LiveInstance>,
    pub events: Vec<StreamEvent>,
    pub selected_instance: usize,
    pub selected_proof_cell: usize,
    pub proof: Option<ProofPayload>,
    pub db_path: PathBuf,
    pub proof_path: Option<PathBuf>,
    pub last_poll: Instant,
    pub last_mem_poll: Instant,
    pub mem: MemorySnapshot,
    pub status_note: String,
    pub speed_history: Vec<u64>,
}

impl App {
    pub fn new(db_path: PathBuf, proof_path: Option<PathBuf>, skip_splash: bool) -> Self {
        let mut app = Self {
            tab: 0,
            tick: 0,
            boot_frames: if skip_splash { 0 } else { 12 },
            demo_mode: false,
            filter: HistoryFilter::All,
            instances: Vec::new(),
            events: Vec::new(),
            selected_instance: 0,
            selected_proof_cell: 0,
            proof: None,
            db_path,
            proof_path,
            last_poll: Instant::now() - Duration::from_secs(10),
            last_mem_poll: Instant::now(),
            mem: snapshot_memory(),
            status_note: "Pure Rust · RAM Guard active".into(),
            speed_history: vec![42, 54, 58, 63, 71, 68, 74, 82, 79, 88, 92, 85, 76, 89, 94, 86, 78, 91, 96, 88],
        };
        if app.db_path.exists() {
            if let Ok(db) = crate::registry_db::RegistryDb::open(app.db_path.clone()) {
                let _ = db.reconcile_stale_running();
            }
        }
        app.reload_proof();
        app.poll_db();
        app
    }

    pub fn reload_proof(&mut self) {
        if let Some(ref p) = self.proof_path {
            if let Ok(raw) = std::fs::read_to_string(p) {
                if let Ok(parsed) = serde_json::from_str::<ProofPayload>(&raw) {
                    self.proof = Some(parsed);
                }
            }
        }
    }

    pub fn poll_db(&mut self) {
        if self.demo_mode {
            self.populate_demo();
            return;
        }
        if !self.db_path.exists() {
            return;
        }
        let Ok(conn) = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        ) else {
            return;
        };
        let _ = conn.busy_timeout(Duration::from_millis(50));

        if let Ok(mut stmt) = conn.prepare(
            "SELECT instance_id, repo, task, harness, status, stage_id, stage_label, \
             progress_pct, prompt_tokens, completion_tokens, tok_per_s, cost_usd, \
             local_saved_usd, bubble, branch, diff_sha \
             FROM instances \
             ORDER BY CASE WHEN status IN ('running','awaiting_approval','needs_input','paused','queued') THEN 0 ELSE 1 END, \
             updated_at DESC LIMIT 30",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                let raw_id: String = r.get(0)?;
                let short_id = if raw_id.len() > 10 {
                    raw_id[raw_id.len() - 10..].to_string()
                } else {
                    raw_id.clone()
                };
                Ok(LiveInstance {
                    id: short_id,
                    raw_id,
                    repo: r.get(1)?,
                    task: r.get(2)?,
                    harness: r.get(3)?,
                    status: r.get(4)?,
                    stage_id: r.get(5)?,
                    stage_label: r.get(6)?,
                    progress_pct: r.get::<_, i64>(7)?.clamp(0, 100) as u16,
                    prompt_tokens: r.get(8)?,
                    completion_tokens: r.get(9)?,
                    tok_per_s: r.get(10)?,
                    cost_usd: r.get(11)?,
                    local_saved_usd: r.get(12)?,
                    bubble: r.get(13)?,
                    branch: r.get::<_, String>(14).unwrap_or_default(),
                    diff_sha: r.get::<_, String>(15).unwrap_or_default(),
                })
            }) {
                self.instances = rows.flatten().collect();
            }
        }

        if let Ok(mut stmt) = conn.prepare(
            "SELECT instance_id, style, message FROM instance_events ORDER BY id DESC LIMIT 12",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                let raw_id: String = r.get(0)?;
                let short_id = if raw_id.len() > 10 {
                    raw_id[raw_id.len() - 10..].to_string()
                } else {
                    raw_id.clone()
                };
                Ok(StreamEvent {
                    instance_id: short_id,
                    style: r.get(1)?,
                    message: r.get(2)?,
                })
            }) {
                let mut evs: Vec<StreamEvent> = rows.flatten().collect();
                evs.reverse();
                self.events = evs;
            }
        }
        self.last_poll = Instant::now();
    }

    pub fn visible_instances(&self) -> Vec<&LiveInstance> {
        self.instances
            .iter()
            .filter(|i| self.filter.matches(&i.status))
            .collect()
    }

    pub fn focused_instance(&self) -> Option<&LiveInstance> {
        let vis = self.visible_instances();
        if vis.is_empty() {
            return self.instances.first();
        }
        vis.get(self.selected_instance.min(vis.len() - 1)).copied()
    }

    pub fn archive_selected(&mut self, restore: bool) {
        let target_raw = {
            let vis = self.visible_instances();
            if vis.is_empty() {
                return;
            }
            let inst = vis[self.selected_instance.min(vis.len() - 1)];
            if !restore && matches!(inst.status.as_str(), "running" | "awaiting_approval" | "needs_input" | "paused" | "queued") {
                self.status_note = "Cannot archive an active or awaiting-approval job".into();
                return;
            }
            inst.raw_id.clone()
        };
        let new_status = if restore { "completed" } else { "archived" };
        if self.demo_mode {
            if let Some(inst) = self.instances.iter_mut().find(|i| i.raw_id == target_raw) {
                inst.status = new_status.into();
            }
            self.status_note = if restore {
                format!("Restored {target_raw} from archive")
            } else {
                format!("Archived {target_raw} (press f to view Archived)")
            };
            return;
        }
        if let Ok(conn) = Connection::open(&self.db_path) {
            let _ = conn.execute(
                "UPDATE instances SET status = ?1 WHERE instance_id = ?2",
                rusqlite::params![new_status, target_raw],
            );
            self.status_note = if restore {
                format!("Restored {target_raw}")
            } else {
                format!("Archived {target_raw} (press f -> Archived)")
            };
            self.poll_db();
        }
    }

    pub fn clear_finished(&mut self) {
        if self.demo_mode {
            self.demo_mode = false;
            self.instances.clear();
            self.events.clear();
            self.status_note = "Exited demo simulation".into();
            return;
        }
        if let Ok(conn) = Connection::open(&self.db_path) {
            let n = conn
                .execute(
                    "DELETE FROM instances WHERE status NOT IN ('running','awaiting_approval','needs_input','paused','queued')",
                    [],
                )
                .unwrap_or(0);
            self.status_note = format!("Cleared {n} finished instance(s)");
            self.poll_db();
        }
    }

    pub fn populate_demo(&mut self) {
        let step = ((self.tick / 14) % 11) as usize;
        let stage = STAGE_ORDER[step];
        let pct = (((step + 1) as f64 / 11.0) * 100.0) as u16;
        let step_agy = (step + 2).min(9);
        self.instances = vec![
            LiveInstance {
                id: "JOB-01".into(),
                raw_id: "JOB-01".into(),
                repo: "tenant-api".into(),
                task: "OAuth2 tenant isolation + RFC-7235 redirect auth strip".into(),
                harness: "CLAUDE".into(),
                status: if step >= 10 { "completed".into() } else { "running".into() },
                stage_id: stage.into(),
                stage_label: stage.to_uppercase(),
                progress_pct: pct,
                prompt_tokens: 4200 + (step as i64 * 450),
                completion_tokens: 1850 + (step as i64 * 210),
                tok_per_s: 74.2,
                cost_usd: 0.2981,
                local_saved_usd: 0.0,
                bubble: format!("Claude Opus 5.5 active at stage `{stage}` in isolated worktree"),
                branch: "wb/run-tenant-01".into(),
                diff_sha: "a03b28b8".into(),
            },
            LiveInstance {
                id: "JOB-02".into(),
                raw_id: "JOB-02".into(),
                repo: "billing-core".into(),
                task: "Event-sourced ledger + nested savepoint rollback isolation".into(),
                harness: "AGY".into(),
                status: "running".into(),
                stage_id: STAGE_ORDER[step_agy].into(),
                stage_label: STAGE_ORDER[step_agy].to_uppercase(),
                progress_pct: (((step_agy + 1) as f64 / 11.0) * 100.0) as u16,
                prompt_tokens: 9400 + (step as i64 * 600),
                completion_tokens: 3200 + (step as i64 * 240),
                tok_per_s: 89.4,
                cost_usd: 0.0,
                local_saved_usd: 0.142,
                bubble: "Google Antigravity verifying hidden FAIL_TO_PASS eval suite".into(),
                branch: "wb/run-ledger-02".into(),
                diff_sha: "9f4c2a1e".into(),
            },
            LiveInstance {
                id: "JOB-03".into(),
                raw_id: "JOB-03".into(),
                repo: "cron-worker".into(),
                task: "ISO-8601 UTC Z parsing & strictly-future cron DOW rollover".into(),
                harness: "DEEPSEEK".into(),
                status: "completed".into(),
                stage_id: "distil".into(),
                stage_label: "SOLVED".into(),
                progress_pct: 100,
                prompt_tokens: 980,
                completion_tokens: 510,
                tok_per_s: 118.4,
                cost_usd: 0.0003,
                local_saved_usd: 0.271,
                bubble: "Pi + DeepSeek V4.1 Flash solved in 11.5s ($0.0003)".into(),
                branch: "wb/run-cron-03".into(),
                diff_sha: "4e8a9c12".into(),
            },
            LiveInstance {
                id: "JOB-04".into(),
                raw_id: "JOB-04".into(),
                repo: "edge-utils".into(),
                task: "Airgapped client slugify + negative test verification".into(),
                harness: "PI+QWEN".into(),
                status: "completed".into(),
                stage_id: "distil".into(),
                stage_label: "SOLVED".into(),
                progress_pct: 100,
                prompt_tokens: 8280,
                completion_tokens: 4767,
                tok_per_s: 56.5,
                cost_usd: 0.0,
                local_saved_usd: 0.096,
                bubble: "Local Qwen3.8-27B Pi LoRA (RTX 5090) shipped ($0.00)".into(),
                branch: "wb/run-utils-04".into(),
                diff_sha: "bd9ec06a".into(),
            },
            LiveInstance {
                id: "ARC-00".into(),
                raw_id: "ARC-00".into(),
                repo: "weatherstar".into(),
                task: "Archived mail-feature loop + security gate proof".into(),
                harness: "PI+QWEN".into(),
                status: "archived".into(),
                stage_id: "distil".into(),
                stage_label: "ARCHIVED".into(),
                progress_pct: 100,
                prompt_tokens: 6120,
                completion_tokens: 2940,
                tok_per_s: 57.1,
                cost_usd: 0.0,
                local_saved_usd: 0.062,
                bubble: "Archived completed run (press u to restore)".into(),
                branch: "wb/archive-00".into(),
                diff_sha: "3d67966a".into(),
            },
        ];
        self.events = vec![
            StreamEvent {
                instance_id: "JOB-04".into(),
                style: "green".into(),
                message: "[NEG VRF] VERIFIED: new tests FAIL on base commit & PASS with fix".into(),
            },
            StreamEvent {
                instance_id: "JOB-03".into(),
                style: "green".into(),
                message: "[SOLVED] Pi + DeepSeek V4.1 Flash finished in 11.5s ($0.0003, 1,100x cheaper)".into(),
            },
            StreamEvent {
                instance_id: "JOB-01".into(),
                style: "yellow".into(),
                message: format!("[{}] Claude Opus 5.5 editing isolated worktree wb/run-tenant-01", stage.to_uppercase()),
            },
            StreamEvent {
                instance_id: "JOB-02".into(),
                style: "cyan".into(),
                message: "[REVIEW] 3/3 base-branch-anchored reviewers approved (0 Trojan Unicode, 0 secrets)".into(),
            },
            StreamEvent {
                instance_id: "JOB-04".into(),
                style: "green".into(),
                message: "[DISTIL] TRACE lesson stored in friction ledger; branch ready for merge".into(),
            },
        ];
    }

    pub fn on_tick(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        if self.boot_frames > 0 {
            self.boot_frames -= 1;
        }
        if self.tick % 8 == 0 {
            let next_val = 62 + ((self.tick * 13 + 7) % 36);
            self.speed_history.push(next_val);
            if self.speed_history.len() > 36 {
                self.speed_history.remove(0);
            }
        }
        if self.last_mem_poll.elapsed() >= Duration::from_secs(2) {
            self.mem = snapshot_memory();
            self.last_mem_poll = Instant::now();
        }
        if self.demo_mode {
            self.populate_demo();
        } else if self.last_poll.elapsed() >= Duration::from_millis(400) {
            self.poll_db();
        }
    }
}

pub fn default_db_path() -> PathBuf {
    let home = env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".workbench-cli").join("instances.db")
}

pub fn find_proof_path() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        candidates.push(cwd.join("proofs").join("multi-harness-proof.json"));
        candidates.push(cwd.join("..").join("proofs").join("multi-harness-proof.json"));
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            for anc in dir.ancestors().take(5) {
                candidates.push(anc.join("proofs").join("multi-harness-proof.json"));
            }
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

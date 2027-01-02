//! Loopback HTTP preview server with canned daemon responses for development and tests.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{json, Value};

use crate::{asset, CSP};

mod agent_profiles;
mod all_sessions;
mod apps;
mod build;
mod changes;
mod model_connections;
mod model_menu;
mod core_notes;
mod computers;
mod open_eva;
mod one_list;
mod other_evas;
mod other_session;
mod paired_memory;
mod projects;
mod templates;
mod threads;
mod voice;
mod work;

const FIXTURE_JSON: &str = include_str!("../testdata/runs.json");
const SCOPED_CARD_KEY: &str = "scoped";
const PREVIEW_SCOPED_APP_KEY: &str =
    "scoped:balanced:changes:scoped:v1:6170700043616c63756c61746f72";
const PREVIEW_SCOPED_APP_LABEL: &str = "opening Calculator";

fn is_legacy_builtin_allow_key(key: &str) -> bool {
    key.starts_with("cmd:")
        || matches!(
            key,
            "tool:write_file" | "tool:edit_file" | "tool:send_file" | "new_packages"
        )
}

fn preview_scoped_allow_key(label: &str) -> String {
    if label == PREVIEW_SCOPED_APP_LABEL {
        return PREVIEW_SCOPED_APP_KEY.to_string();
    }
    let mut key = String::with_capacity(34 + label.len() * 2);
    key.push_str("scoped:balanced:changes:scoped:v1:");
    for b in label.as_bytes() {
        use std::fmt::Write as _;
        let _ = write!(&mut key, "{b:02x}");
    }
    key
}

/// Minimal valid 1x1 RGB PNG for preview `/api/files/artifact` image responses.
const PREVIEW_PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x50, 0x58, 0x30, 0x01,
    0x00, 0x02, 0x34, 0x01, 0x51, 0x9a, 0x95, 0xc7, 0xf3, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e,
    0x44, 0xae, 0x42, 0x60, 0x82,
];

struct FixtureData {
    wb_version: String,
    as_of: String,
    runs: Vec<Value>,
}

impl FixtureData {
    fn load() -> Self {
        let parsed: Value =
            serde_json::from_str(FIXTURE_JSON).expect("embedded runs fixture must be valid JSON");
        let wb_version = parsed["wb_version"]
            .as_str()
            .unwrap_or("1.10.0")
            .to_string();
        let as_of = parsed["as_of"]
            .as_str()
            .unwrap_or("2026-12-03T16:40:00Z")
            .to_string();
        let mut runs = parsed["runs"].as_array().cloned().unwrap_or_default();
        runs.push(json!({
            "id": "run-20261203-153000-r9a0",
            "title": "Benchmark inference batch size on remote worker",
            "kind": "run",
            "workflow": "sdlc",
            "repo": "demo-worker",
            "profile": "default-profile",
            "harness": "agent",
            "autonomy": "guarded",
            "machine": "gpu-box",
            "status": "done",
            "state": "done",
            "state_label": "Finished",
            "verification": {
                "state": "passed",
                "label": "Verified",
                "detail": "All remote checks passed on gpu-box."
            },
            "stage": {
                "id": "verify",
                "title": "Verify",
                "index": 6,
                "count": 6
            },
            "progress_pct": 100,
            "started_at": "2026-12-03T15:10:00Z",
            "updated_at": "2026-12-03T15:30:00Z",
            "finished_at": "2026-12-03T15:30:00Z",
            "elapsed_s": 1200,
            "cost_usd": 0.08,
            "tokens": {
                "prompt": 2400,
                "completion": 1600
            },
            "live": null,
            "needs": null,
            "task": {
                "text": "Benchmark inference batch size on gpu-box and record throughput.",
                "chars": 64,
                "truncated": false
            },
            "timeline": [
                {
                    "id": "verify",
                    "title": "Verify",
                    "state": "done",
                    "started_at": "2026-12-03T15:25:00Z",
                    "finished_at": "2026-12-03T15:30:00Z",
                    "seconds": 300,
                    "model": null,
                    "cost_usd": null,
                    "detail": "Remote cargo test --workspace passed."
                }
            ],
            "result": {
                "summary": "Batch size 8 improved throughput by 22% with zero test regressions."
            }
        }));
        Self {
            wb_version,
            as_of,
            runs,
        }
    }
}

struct PreviewPackJob {
    job_id: String,
    pack_id: String,
    pack_name: String,
    state: String,
    cancel_requested: bool,
    download_own_model: bool,
    polls: u32,
    overall_total_bytes: u64,
}

struct PreviewState {
    next_msg_id: i64,
    next_thread_id: u64,
    next_pack_job_id: u64,
    next_routine_id: u64,
    next_routine_run_id: u64,
    threads: Vec<Value>,
    /// Chats that Undo can still bring back.
    deleted_threads: Vec<Value>,
    /// Images, videos and text files sent in a chat, with their type and bytes.
    chat_files: std::collections::HashMap<String, (Value, Vec<u8>)>,
    /// Whether agents may watch videos, and who does when the model of a chat takes none.
    video: (bool, String),
    messages: Vec<Value>,
    active_plugin_turns: std::collections::HashMap<(String, String), usize>,
    approvals: Vec<Value>,
    machines: Vec<Value>,
    other_eva_found: bool,
    pack_states: std::collections::HashMap<String, Value>,
    active_pack_job: Option<PreviewPackJob>,
    routines: Vec<Value>,
    routine_runs: std::collections::HashMap<String, Vec<Value>>,
    factories: Vec<Value>,
    pending_factory_confirms: std::collections::HashMap<String, Value>,
    next_factory_confirm_id: u64,
    // Synthetic generation for this in-memory preview. No worker is launched.
    factory_revision: u64,
    personal_templates: templates::PersonalGallery,
    local_checks: u64,
    route_policy: String,
    route_source: String,
    route_changed_at: Option<String>,
    /// The owner's first pick for runs under `default` (`None`: the file's value).
    route_first_pick: Option<String>,
    /// Whether the Antigravity command line is installed (switched off to show `agy_missing`).
    route_agy_installed: bool,
    models: PreviewModelOrder,
    ended_sessions: std::collections::HashMap<String, String>,
    custom_mcp_servers: Vec<Value>,
    work_level: String,
    work_level_set_at: Option<String>,
    work_level_set_from: Option<String>,
    work_level_history: Vec<Value>,
    next_work_level_change: u64,
    phone: PreviewPhone,
    /// Runs started from the "New run" form (`POST /api/wb/launch`), newest first.
    started_runs: Vec<Value>,
    /// Replies sent to waiting runs (`POST /api/runs/{id}/reply`): run id to `execute`.
    run_replies: std::collections::HashMap<String, bool>,
    /// Active chat engine & FreeHand settings (`GET/PUT /api/settings/harness`).
    chat_engine: String,
    chat_mode: String,
    freehand_provider: String,
    freehand_model: Option<String>,
    freehand_effort: String,
    freehand_local_lane: Option<String>,
    freehand_enable_thinking: bool,
    /// FreeHand moves to the ChatGPT plan when Gemini reaches its limit.
    freehand_switch_on_limit: bool,
    freehand_batteries_installed: bool,
    /// Pending structured question batches (`GET /api/questions`, `POST /api/questions/{id}/answer`).
    pending_questions: Vec<Value>,
    /// Session-scoped tool allowances keyed by `(dot_id, thread_id)`.
    session_allows: std::collections::HashMap<(String, String), Vec<Value>>,
    next_question_batch_id: u64,
    /// Saved plugin accounts with realistic 16-hex IDs (`POST/PUT/DELETE /api/local/plugins/accounts`).
    plugin_accounts: Vec<Value>,
    next_plugin_account_seq: u64,
    /// Active preview terminal sessions (`/api/local/terminal/sessions`).
    terminal_sessions: Vec<Value>,
    next_terminal_session_seq: u64,
    model_router_preferred_vendor: Option<String>,
    agent_profiles: agent_profiles::Profiles,
    shared_providers: Vec<Value>,
    next_example_id: u64,
    default_shared_provider: Option<String>,
    harness_defaults: std::collections::HashMap<String, Value>,
    engine_ready: bool,
    engine_server_running: bool,
    engine_server_model: Option<String>,
    engine_port: u16,
    engine_context: u64,
    engine_job_seq: u64,
    model_downloads: std::collections::HashMap<String, Value>,
    downloaded_local_models: std::collections::HashSet<String>,
    paired_memory: paired_memory::Demo,
    memory_config: Value,
    memory_scopes: Vec<Value>,
    memory_entries: Vec<Value>,
    core_notes: core_notes::Demo,
    model_menu: model_menu::Demo,
    grouped_scopes: std::collections::BTreeSet<String>,
    next_memory_entry_id: u64,
    secrets_config: Value,
    secrets_vault: std::collections::HashMap<String, String>,
}

// Only the explicit preview scenario supplies automatically saved lines.
// Creating notes through the ordinary form always produces manual entries.
impl PreviewState {
    fn seed_memory(&mut self) {
        for (name, lines, manual) in [
            ("Lantern Room", &["Check sunlight.", "Check  sunlight.", "Keep the jade finish."][..], 0),
            ("Kite", &["Check balance.", "Check  balance."][..], 55),
        ] {
            let path = format!("/home/user/dev/{name}");
            let id = format!("folder:{path}");
            if self.memory_scopes.iter().any(|s| s["id"] == id) { continue; }
            self.memory_scopes.push(json!({
                "id": id, "kind":"folder", "label":name, "path":path,
                "enabled":true, "auto_practices":true, "entry_count":lines.len()+manual
            }));
            for i in 0..lines.len()+manual {
                let (source, title, body) = if let Some(line) = lines.get(i) {
                    ("marked", "From a message".to_string(), *line)
                } else {
                    ("user", format!("Manual {}", i-lines.len()+1), "Review the kite before export.")
                };
                self.memory_entries.insert(0, json!({
                    "id":format!("{source}_preview_{}",self.next_memory_entry_id), "scope_id":id,
                    "source":source, "kind":"lesson", "title":title, "body":body, "tags":[],
                    "helpful_count":0, "unhelpful_count":0, "updated_at":"2026-12-14T12:00:00Z"
                }));
                self.next_memory_entry_id += 1;
            }
        }
    }

    fn memory_preview(&self, id: &str) -> Value {
        let mut lines: Vec<_> = self.memory_entries.iter()
            .filter(|e| e["scope_id"] == id && e["source"] == "marked").collect();
        let marked = lines.len();
        let score = |e: &&Value| e["helpful_count"].as_i64().unwrap_or(0) - e["unhelpful_count"].as_i64().unwrap_or(0);
        lines.retain(|e| score(e) >= 0);
        lines.sort_by_key(|e| std::cmp::Reverse(score(e)));
        let mut groups = std::collections::BTreeMap::new();
        for e in &lines {
            let body = e["body"].as_str().unwrap_or_default();
            let key = (e["kind"].as_str(), body.split_whitespace().collect::<Vec<_>>());
            let pair = groups.entry(key).or_insert((*e, 0));
            pair.1 += 1;
        }
        let after = groups.len();
        let repeated: Vec<_> = groups.into_values().filter(|(_,count)| *count > 1)
            .map(|(e,count)| json!({"kind":e["kind"],"body":e["body"],"count":count})).collect();
        json!({
            "scope_id":id, "enabled":self.grouped_scopes.contains(id), "marked_count":marked,
            "eligible_count":lines.len(), "after_count":after,
            "repeated_count":lines.len()-after, "groups":repeated
        })
    }
}

/// Phone pairing as the preview plays it: one waiting code at most, and the last phone that connected.
struct PreviewPhone {
    /// Whether `/api/health` lists `phone_pairing` (switched off to show an older Eva).
    feature: bool,
    /// Whether a phone could reach this computer; when not, a start answers with notes and no code.
    reachable: bool,
    /// Unix seconds when the waiting code runs out.
    waiting_until: Option<u64>,
    last_claim: Option<Value>,
}

/// The model order as the preview plays it (`/api/models/order`): the file order is the scenario's
/// sample models; the owner's choice is laid over it here, as the daemon does.
struct PreviewModelOrder {
    /// Whether `/api/health` lists `model_order` (switched off to show an older Eva).
    feature: bool,
    /// Whether `/api/health` lists `run_route_first_pick` (switched off to show an older Eva).
    first_pick_feature: bool,
    /// Whether the owner stored a choice (`source` is `owner`).
    stored: bool,
    order: Vec<String>,
    off: Vec<String>,
    changed_at: Option<String>,
    /// Models whose key could not be found at start, with the reason (preview toggle).
    not_ready: Vec<(String, String)>,
    /// Makes every change fail with `storage_error` (preview toggle).
    fail_storage: bool,
}

impl PreviewModelOrder {
    fn initial() -> Self {
        Self {
            feature: true,
            first_pick_feature: true,
            stored: false,
            order: Vec::new(),
            off: Vec::new(),
            changed_at: None,
            not_ready: Vec::new(),
            fail_storage: false,
        }
    }
}

impl PreviewState {
    fn pending_tools(&self) -> impl Iterator<Item = (&str, String, &str)> {
        self.approvals.iter().filter_map(|card| {
            if card["status"] != "pending" || card["kind"] != "harness_tool" {
                return None;
            }
            let payload: Value = serde_json::from_str(card["action_payload_json"].as_str()?).ok()?;
            Some((
                card["source_dot"].as_str()?,
                payload["thread_id"].as_str()?.to_owned(),
                card["id"].as_str()?,
            ))
        })
    }

    fn initial(scenario: PreviewScenario) -> Self {
        let mut pack_states = std::collections::HashMap::new();
        match scenario {
            PreviewScenario::NothingSetUp | PreviewScenario::ModelFoundNoLane => {
                pack_states.insert("coding-helper".into(), json!({ "state": "not_set_up" }));
                pack_states.insert("writing-research".into(), json!({ "state": "not_set_up" }));
                pack_states.insert("cloud-assistant".into(), json!({ "state": "not_set_up" }));
                pack_states.insert("heavy-vision".into(), json!({ "state": "not_set_up" }));
                pack_states.insert("daily-helper".into(), json!({ "state": "not_set_up" }));
            }
            PreviewScenario::Default | PreviewScenario::AllDone => {
                pack_states.insert("coding-helper".into(), json!({ "state": "not_set_up" }));
                pack_states.insert(
                    "writing-research".into(),
                    json!({
                        "state": "partly_set_up",
                        "missing": ["Local model file is still missing."]
                    }),
                );
                pack_states.insert("cloud-assistant".into(), json!({ "state": "ready" }));
                pack_states.insert("heavy-vision".into(), json!({ "state": "not_set_up" }));
                pack_states.insert("daily-helper".into(), json!({ "state": "not_set_up" }));
            }
        }
        let morning_last_run = json!({
            "id": "run-rt-101",
            "routine_id": "rt-morning",
            "scheduled_for": "2026-12-03T07:30:00Z",
            "started_at": "2026-12-03T07:30:02Z",
            "finished_at": "2026-12-03T07:30:18Z",
            "outcome": "done",
            "summary": "Two runs finished cleanly overnight in demo-repo and one item is waiting for your approval.",
            "thread_id": "th-morning",
            "tools_used": [
                {
                    "name": "read_page",
                    "summary": "Read overnight runs summary page",
                    "failed": false,
                    "duration_ms": 210
                },
                {
                    "name": "list_dir",
                    "summary": "Listed files in /home/user/demo-repo",
                    "failed": false,
                    "duration_ms": 45
                }
            ],
            "refused": []
        });
        let morning_older_run = json!({
            "id": "run-rt-100",
            "routine_id": "rt-morning",
            "scheduled_for": "2026-12-02T07:30:00Z",
            "started_at": "2026-12-02T07:30:01Z",
            "finished_at": "2026-12-02T07:30:14Z",
            "outcome": "done",
            "summary": "Checked demo-repo status. No failed runs.",
            "thread_id": "th-morning",
            "tools_used": [
                {
                    "name": "list_dir",
                    "summary": "Listed files in /home/user/demo-repo",
                    "failed": false,
                    "duration_ms": 38
                }
            ],
            "refused": [
                "Did not run a shell command because routines only read."
            ]
        });
        let morning_missed_run = json!({
            "id": "run-rt-099",
            "routine_id": "rt-morning",
            "scheduled_for": "2026-12-01T07:30:00Z",
            "started_at": "2026-12-01T07:30:00Z",
            "finished_at": "2026-12-01T07:30:00Z",
            "outcome": "missed",
            "summary": "Eva was not running at 07:30.",
            "thread_id": "",
            "tools_used": [],
            "refused": []
        });

        let pr_last_run = json!({
            "id": "run-rt-201",
            "routine_id": "rt-pr-watch",
            "scheduled_for": "2026-12-03T12:00:00Z",
            "started_at": "2026-12-03T12:00:01Z",
            "finished_at": "2026-12-03T12:00:09Z",
            "outcome": "failed",
            "summary": "Could not reach GitHub before the timeout.",
            "thread_id": "th-scout-1",
            "tools_used": [
                {
                    "name": "github:read_pr",
                    "summary": "Checked open pull requests in demo-repo",
                    "failed": true,
                    "duration_ms": 8000
                }
            ],
            "refused": []
        });
        let pr_skipped_run = json!({
            "id": "run-rt-200",
            "routine_id": "rt-pr-watch",
            "scheduled_for": "2026-12-03T06:00:00Z",
            "started_at": "2026-12-03T06:00:00Z",
            "finished_at": "2026-12-03T06:00:00Z",
            "outcome": "skipped",
            "summary": "Skipped because the previous run was still going.",
            "thread_id": "",
            "tools_used": [],
            "refused": []
        });

        let release_last_run = json!({
            "id": "run-rt-301",
            "routine_id": "rt-release-notes",
            "started_at": "2026-12-02T16:00:00Z",
            "finished_at": "2026-12-02T16:00:05Z",
            "outcome": "stopped",
            "summary": "Stopped before finishing.",
            "thread_id": "th-main",
            "tools_used": [],
            "refused": []
        });

        let failure_watch_last_run = json!({
            "id": "run-rt-401",
            "routine_id": "rt-run-failure-watch",
            "trigger": {
                "kind": "run",
                "run_id": "run-20261203-140000-b7c8",
                "outcome": "failed"
            },
            "started_at": "2026-12-03T14:22:15Z",
            "finished_at": "2026-12-03T14:22:28Z",
            "outcome": "done",
            "summary": "The safety check held back **Clean up unused database indexes**.\n\nTo inspect the failing check locally, run:\n\n```bash\nwb inspect run-20261203-140000-b7c8\n```\n\n- Found `migration_guard` flagged a staging index drop.\n- No files were changed.",
            "thread_id": "th-morning",
            "tools_used": [
                {
                    "name": "read_page",
                    "summary": "Read failure report for run-20261203-140000-b7c8",
                    "failed": false,
                    "duration_ms": 140
                }
            ],
            "refused": []
        });

        let daily_digest_last_run = json!({
            "id": "run-rt-501",
            "routine_id": "rt-daily-digest",
            "trigger": { "kind": "schedule" },
            "started_at": "2026-12-03T18:00:02Z",
            "finished_at": "2026-12-03T18:00:14Z",
            "outcome": "done",
            "summary": "Daily digest for demo-repo: 2 merged changes, 1 waiting approval, and all local checks passed.",
            "thread_id": "th-main",
            "tools_used": [
                {
                    "name": "read_page",
                    "summary": "Read daily activity in /home/user/demo-repo",
                    "failed": false,
                    "duration_ms": 180
                }
            ],
            "refused": []
        });

        let routines = vec![
            json!({
                "id": "rt-morning",
                "name": "Morning briefing",
                "prompt": "Check overnight runs in demo-repo and list anything waiting for me.",
                "agent": "eva",
                "schedule": { "kind": "weekdays", "time": "07:30" },
                "enabled": true,
                "plugins": ["github"],
                "created_at": "2026-11-28T09:00:00Z",
                "updated_at": "2026-12-03T07:30:18Z",
                "next_run_at": "2026-12-04T07:30:00Z",
                "last_run": morning_last_run
            }),
            json!({
                "id": "rt-daily-digest",
                "name": "Daily workspace digest",
                "prompt": "At the end of each day, summarize finished runs and open notes in demo-repo.",
                "agent": "eva",
                "schedule": { "kind": "daily", "time": "18:00" },
                "enabled": true,
                "plugins": [],
                "created_at": "2026-11-29T18:00:00Z",
                "updated_at": "2026-12-03T18:00:14Z",
                "next_run_at": "2026-12-04T18:00:00Z",
                "last_run": daily_digest_last_run
            }),
            json!({
                "id": "rt-pr-watch",
                "name": "Open pull request check",
                "prompt": "Summarize open pull requests and recent build failures in demo-repo.",
                "agent": "scout",
                "schedule": { "kind": "every_hours", "hours": 6 },
                "enabled": true,
                "plugins": ["github"],
                "created_at": "2026-11-30T10:00:00Z",
                "updated_at": "2026-12-03T12:00:09Z",
                "next_run_at": "2026-12-04T12:00:00Z",
                "last_run": pr_last_run
            }),
            json!({
                "id": "rt-run-failure-watch",
                "name": "Failed run summary",
                "prompt": "When a run fails, read its report and tell me what went wrong.",
                "agent": "eva",
                "schedule": { "kind": "after_run", "when": "failed" },
                "enabled": true,
                "plugins": [],
                "created_at": "2026-12-01T11:00:00Z",
                "updated_at": "2026-12-03T14:22:28Z",
                "last_run": failure_watch_last_run
            }),
            json!({
                "id": "rt-release-notes",
                "name": "Weekly release notes draft",
                "prompt": "Summarize merged changes in demo-repo for the weekly release notes.",
                "agent": "eva",
                "schedule": { "kind": "manual" },
                "enabled": false,
                "plugins": [],
                "created_at": "2026-11-25T15:00:00Z",
                "updated_at": "2026-12-02T16:00:05Z",
                "last_run": release_last_run
            }),
        ];

        let mut routine_runs = std::collections::HashMap::new();
        routine_runs.insert(
            "rt-morning".into(),
            vec![morning_last_run, morning_older_run, morning_missed_run],
        );
        routine_runs.insert("rt-daily-digest".into(), vec![daily_digest_last_run]);
        routine_runs.insert(
            "rt-pr-watch".into(),
            vec![pr_last_run, pr_skipped_run],
        );
        routine_runs.insert(
            "rt-run-failure-watch".into(),
            vec![failure_watch_last_run],
        );
        routine_runs.insert("rt-release-notes".into(), vec![release_last_run]);

        let mut state = Self {
            next_msg_id: 10,
            next_thread_id: 5,
            deleted_threads: Vec::new(),
            chat_files: Default::default(),
            video: (true, String::new()),
            active_plugin_turns: Default::default(),
            next_pack_job_id: 1,
            next_routine_id: 6,
            next_routine_run_id: 502,
            pack_states,
            active_pack_job: None,
            routines,
            routine_runs,
            threads: vec![
                json!({
                    "id": "th-main",
                    "dot_id": "eva",
                    "project_id": null,
                    "title": "General",
                    "created_at": "2026-12-03T09:00:00Z",
                    "updated_at": "2026-12-03T16:35:00Z"
                }),
                json!({
                    "id": "th-morning",
                    "dot_id": "eva",
                    "project_id": null,
                    "title": "Morning check-in",
                    "created_at": "2026-12-03T08:15:00Z",
                    "updated_at": "2026-12-03T08:22:00Z"
                }),
                json!({
                    "id": "th-scout-1",
                    "dot_id": "scout",
                    "project_id": null,
                    "title": "Repository health",
                    "created_at": "2026-12-02T14:00:00Z",
                    "updated_at": "2026-12-02T14:12:00Z"
                }),
                json!({
                    "id": "th-builder-1",
                    "dot_id": "builder",
                    "project_id": null,
                    "title": "Settings page refactor",
                    "created_at": "2026-12-03T11:00:00Z",
                    "updated_at": "2026-12-03T11:30:00Z"
                }),
                json!({
                    "id": "th-forge-1",
                    "dot_id": "forge",
                    "project_id": null,
                    "title": "Build checks",
                    "created_at": "2026-12-03T13:00:00Z",
                    "updated_at": "2026-12-03T13:05:00Z"
                }),
            ],
            messages: vec![
                json!({
                    "id": 1,
                    "dot_id": "eva",
                    "thread_id": "th-morning",
                    "sender": "user",
                    "model_used": "",
                    "turn_id": "turn-morning-1",
                    "route_engine": "harness",
                    "content": "What finished overnight?",
                    "created_at": "2026-12-03T08:15:00Z"
                }),
                json!({
                    "id": 2,
                    "dot_id": "eva",
                    "thread_id": "th-morning",
                    "sender": "assistant",
                    "model_used": "demo-model",
                    "turn_id": "turn-morning-1",
                    "content": "Two runs finished cleanly: **Add retry backoff to webhook delivery** and **Tidy up README examples**.",
                    "tools_used": [
                        {
                            "name": "read_page",
                            "summary": "Read overnight runs summary page",
                            "failed": false,
                            "duration_ms": 210
                        },
                        {
                            "name": "read_page",
                            "summary": "Read demo-repo status page",
                            "failed": false,
                            "duration_ms": 180
                        },
                        {
                            "name": "open_skill",
                            "summary": "Opened morning-briefing skill",
                            "failed": false,
                            "duration_ms": 95
                        }
                    ],
                    "tools_used_omitted": 1,
                    "notices": [
                        {
                            "kind": "memory_saved",
                            "text": "Saved a morning summary note to memory."
                        }
                    ],
                    "created_at": "2026-12-03T08:15:04Z"
                }),
                json!({
                    "id": 3,
                    "dot_id": "scout",
                    "thread_id": "th-scout-1",
                    "sender": "user",
                    "model_used": "",
                    "content": "Are there any failing checks in demo-repo?",
                    "created_at": "2026-12-02T14:00:00Z"
                }),
                json!({
                    "id": 4,
                    "dot_id": "scout",
                    "thread_id": "th-scout-1",
                    "sender": "assistant",
                    "model_used": "demo-model",
                    "content": "All unit tests on `main` are passing. One flaky login test is currently being investigated.",
                    "created_at": "2026-12-02T14:00:03Z"
                }),
                json!({
                    "id": 5,
                    "dot_id": "eva",
                    "thread_id": "",
                    "sender": "user",
                    "model_used": "",
                    "content": "Keep an eye on the overnight runs in demo-repo.",
                    "created_at": "2026-12-02T22:10:00Z"
                }),
                json!({
                    "id": 6,
                    "dot_id": "eva",
                    "thread_id": "",
                    "sender": "assistant",
                    "model_used": "demo-model",
                    "content": "Will do. I will flag anything that waits for your approval or gets held back.",
                    "created_at": "2026-12-02T22:10:03Z"
                }),
                json!({
                    "id": 7,
                    "dot_id": "builder",
                    "thread_id": "th-builder-1",
                    "sender": "user",
                    "model_used": "",
                    "content": "Check if the settings page builds cleanly.",
                    "created_at": "2026-12-03T11:30:00Z"
                }),
            ],
            approvals: vec![
                json!({
                    "id": "apr-20261203-01",
                    "dedupe_key": "wb-approval:run-20261203-150000-c3d4",
                    "source_dot": "eva",
                    "kind": "wb_approval",
                    "title": "Continue settings page refactor",
                    "body": "Approve the proposed plan for demo-repo so the build stage can start.\n\n1. Move theme and route controls into clear cards.\n2. Keep existing keyboard shortcuts and focus outlines.\n3. Run the full test suite before finishing.\n\n---\nDraft check: Passed automatic check and is ready for your approval. (94% evidence)\nNo issues found.\nSummary: Plan stays inside demo-repo and matches the requested scope.",
                    "action_payload_json": "{\"run_id\":\"run-20261203-150000-c3d4\",\"repo\":\"demo-repo\"}",
                    "status": "pending",
                    "created_at": "2026-12-03T15:18:00Z",
                    "decided_at": null,
                    "decision_note": null,
                    "decided_by": null,
                    "decided_via": null,
                    "execution": {
                        "state": "pending",
                        "label": "Not started",
                        "decision": null,
                        "command": null,
                        "argv": null,
                        "planned": {
                            "approve": "wb approve run-20261203-150000-c3d4",
                            "decline": "wb reject run-20261203-150000-c3d4"
                        },
                        "attempt": 0,
                        "decided_by": null,
                        "decided_via": null,
                        "decided_at": null,
                        "started_at": null,
                        "finished_at": null,
                        "exit_code": null,
                        "output_excerpt": null,
                        "reason": null,
                        "resolved_by": null,
                        "resolved_at": null,
                        "can_check": false,
                        "can_retry": false,
                        "can_mark_done": false
                    }
                }),
                json!({
                    "id": "apr-expired-01",
                    "dedupe_key": "harness-tool:turn-preview-expired",
                    "source_dot": "forge",
                    "kind": "harness_tool",
                    "title": "Run a command in demo-repo",
                    "body": "Command:\ncargo clean --package demo-app",
                    "action_payload_json": "{\"tool\":\"run_command\",\"summary\":\"Run a command in demo-repo\",\"detail\":\"cargo clean --package demo-app\",\"workspace\":\"/home/user/demo-repo\",\"dot_id\":\"forge\",\"thread_id\":\"th-forge-1\",\"turn_id\":\"turn-preview-expired\"}",
                    "status": "expired",
                    "created_at": "2026-12-03T12:00:00Z",
                    "decided_at": null,
                    "decision_note": null,
                    "decided_by": null,
                    "decided_via": null,
                    "execution": null
                }),
            ],
            other_eva_found: false,
            machines: vec![
                json!({
                    "name": "gpu-box",
                    "target": "user@192.0.2.10",
                    "address": "192.0.2.10",
                    "user": "user",
                    "require_pq_kex": true,
                    "pair_command": "eva machines pair gpu-box",
                    "last_check": {
                        "checked_at": "2026-12-03T16:20:00Z",
                        "reachable": true,
                        "kex_algorithm": "mlkem768x25519-sha256",
                        "pq_kex": true
                    },
                    "system": "Fedora Linux 43",
                    "os": "posix"
                }),
                json!({
                    "name": "build-node",
                    "target": "user@192.0.2.20",
                    "address": "192.0.2.20",
                    "user": "user",
                    "require_pq_kex": false,
                    "pair_command": "eva machines pair build-node",
                    "last_check": null
                }),
            ],
            factories: match scenario {
                PreviewScenario::NothingSetUp | PreviewScenario::ModelFoundNoLane => vec![],
                _ => vec![
                    json!({
                        "name": "demo-app",
                        "folder": "/home/user/demo-repo",
                        "level": "guarded",
                        "autonomous": false,
                        "worker": "auto",
                        "rules_file": "AGENTS.md",
                        "checks": ["cargo test"],
                        "checks_proven": true,
                        "deliver": { "mode": "branch", "merge_to_main": false },
                        "limits": {}
                    }),
                    json!({
                        "name": "demo-worker",
                        "folder": "/home/user/demo-worker",
                        "level": "guarded",
                        "autonomous": false,
                        "worker": "auto",
                        "rules_file": "AGENTS.md",
                        "checks": ["cargo test --workspace"],
                        "checks_proven": true,
                        "deliver": { "mode": "branch", "merge_to_main": false },
                        "limits": {},
                        "machine": "gpu-box",
                        "source": "remote"
                    }),
                ],
            },
            pending_factory_confirms: std::collections::HashMap::new(),
            next_factory_confirm_id: 1,
            factory_revision: 1,
            local_checks: 1,
            route_policy: "default".to_string(),
            route_source: "config".to_string(),
            personal_templates: templates::PersonalGallery::default(),
            route_changed_at: None,
            route_first_pick: None,
            route_agy_installed: true,
            models: PreviewModelOrder::initial(),
            ended_sessions: std::collections::HashMap::new(),
            work_level: "balanced".to_string(),
            work_level_set_at: Some("2026-12-03T09:00:00Z".to_string()),
            work_level_set_from: Some("setup".to_string()),
            work_level_history: vec![json!({
                "at": "2026-12-03T09:00:00Z",
                "from": "safe",
                "to": "balanced",
                "set_from": "setup"
            })],
            next_work_level_change: 1,
            phone: PreviewPhone {
                feature: true,
                reachable: true,
                waiting_until: None,
                last_claim: Some(json!({
                    "device_name": "Demo iPhone",
                    "kind": "phone",
                    "at": "2026-12-03T08:30:00Z"
                })),
            },
            started_runs: Vec::new(),
            run_replies: std::collections::HashMap::new(),
            chat_engine: "harness".to_string(),
            chat_mode: "chat".to_string(),
            freehand_provider: "openai-responses".to_string(),
            freehand_model: None,
            freehand_effort: "medium".to_string(),
            freehand_local_lane: Some("local-gpu".to_string()),
            freehand_enable_thinking: true,
            freehand_switch_on_limit: false,
            freehand_batteries_installed: false,
            pending_questions: vec![json!({
                "id": "qb-preview-1",
                "dot_id": "eva",
                "thread_id": "th-morning",
                "title": "Clarify release scope",
                "intro": "Answer these before starting the build.",
                "questions": [
                    {
                        "id": "target",
                        "header": "Target",
                        "prompt": "Which environment should we verify first?",
                        "options": [
                            { "id": "staging", "label": "Staging", "description": "Safe pre-release check", "recommended": true },
                            { "id": "local", "label": "Local only", "description": "Run loopback checks on this computer", "recommended": false }
                        ],
                        "multi_select": false,
                        "allow_other": true
                    },
                    {
                        "id": "checks",
                        "header": "Checks",
                        "prompt": "Which checks should run before finishing?",
                        "options": [
                            { "id": "unit", "label": "Unit tests", "description": "Fast crate tests", "recommended": true },
                            { "id": "lint", "label": "Lint & scan", "description": "Secret and static checks", "recommended": true }
                        ],
                        "multi_select": true,
                        "allow_other": true
                    }
                ]
            })],
            next_question_batch_id: 2,
            session_allows: std::collections::HashMap::new(),
            plugin_accounts: vec![
                json!({
                    "id": "a1b2c3d4e5f60001",
                    "service": "github",
                    "label": "GitHub work",
                    "name": "github-work",
                    "ready": true,
                    "needs_key": false,
                    "key_state": "ready",
                    "read_only": true,
                    "fields": {},
                    "enabled_harnesses": ["eva", "freehand"],
                    "enabled_projects": []
                }),
                json!({
                    "id": "a1b2c3d4e5f60002",
                    "service": "linear",
                    "label": "Linear team",
                    "name": "linear-team",
                    "ready": false,
                    "needs_key": true,
                    "key_state": "needed",
                    "read_only": true,
                    "fields": {},
                    "enabled_harnesses": ["eva"],
                    "enabled_projects": []
                }),
                json!({
                    "id": "a1b2c3d4e5f60003",
                    "service": "slack",
                    "label": "Slack workspace",
                    "name": "slack-workspace",
                    "ready": true,
                    "needs_key": false,
                    "key_state": "ready",
                    "read_only": true,
                    "fields": {},
                    "enabled_harnesses": ["eva", "freehand"],
                    "enabled_projects": []
                }),
            ],
            next_plugin_account_seq: 4,
            terminal_sessions: vec![json!({
                "session_id": "term-preview-1",
                "shell": "/bin/bash",
                "command": "/bin/bash",
                "cwd": "/home/user/demo-repo",
                "cols": 100,
                "rows": 28,
                "attached": false
            })],
            next_terminal_session_seq: 2,
            custom_mcp_servers: vec![json!({
                "id": "demo-fs",
                "name": "Demo file helper",
                "transport": {
                    "kind": "stdio",
                    "command": "/usr/local/bin/mcp-demo-fs",
                    "args": ["--root", "/home/user/demo-repo"],
                    "env_keys": []
                },
                "enabled": false,
                "approved_command": false,
                "created_at": "2026-12-03T14:00:00Z",
                "notes": ""
            })],
            model_router_preferred_vendor: None,
            agent_profiles: agent_profiles::Profiles::new(scenario),
            shared_providers: Vec::new(),
            next_example_id: 1,
            model_menu: model_menu::Demo::default(),
            default_shared_provider: None,
            harness_defaults: std::collections::HashMap::new(),
            engine_ready: false,
            engine_server_running: false,
            engine_server_model: None,
            engine_port: 10532,
            engine_context: 8192,
            engine_job_seq: 0,
            model_downloads: std::collections::HashMap::new(),
            downloaded_local_models: std::collections::HashSet::new(),
            paired_memory: paired_memory::Demo::default(),
            memory_config: json!({
                "global_memory_enabled": false,
                "folder_memory_default": false,
                "auto_best_practices": false,
                "carry_harness_settings": false
            }),
            memory_scopes: vec![json!({
                "id": "global",
                "kind": "global",
                "path": null,
                "label": "Global workspace memory",
                "enabled": false,
                "auto_practices": false,
                "entry_count": 0
            })],
            memory_entries: Vec::new(),
            core_notes: Default::default(),
            grouped_scopes: Default::default(),
            next_memory_entry_id: 1,
            secrets_config: json!({
                "mode": "auto",
                "restore_in_tools": true
            }),
            secrets_vault: std::collections::HashMap::new(),
        };
        if scenario == PreviewScenario::NothingSetUp {
            // Someone who starts has no chats yet either.
            state.threads.clear();
            state.messages.clear();
        } else if scenario == PreviewScenario::ModelFoundNoLane {
            // Fresh install with a detected local server has no chats, routines or approvals yet.
            state.threads.clear();
            state.messages.clear();
            state.approvals.clear();
            state.routines.clear();
        }
        state
    }
}

/// Canned setup state served by [`PreviewServer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewScenario {
    /// Standard demo state with a ready lane, installed agents, and sample data.
    #[default]
    Default,
    /// Fresh install: no model lane, no running local server, no working cloud sign-in, no agents, no ready pack.
    NothingSetUp,
    /// Model server and cloud sign-in detected, at least one agent installed, but no model lane is enabled and answering.
    ModelFoundNoLane,
    /// All five First steps complete.
    AllDone,
}

struct ServerContext {
    fixture: FixtureData,
    driver: Option<BrowserFixture>,
    scenario: PreviewScenario,
    state: Mutex<PreviewState>,
    projects: Mutex<projects::ProjectsPreview>,
    work: Mutex<work::WorkPreview>,
    build: Mutex<build::BuildPreview>,
    changes: Mutex<changes::ChangesPreview>,
    voice: Mutex<voice::Voice>,
}

impl ServerContext {
    fn web_asset(&self, path: &str) -> Option<(&'static str, &[u8])> {
        if let Some(driver) = &self.driver {
            if matches!(path, "/" | "/index.html") {
                return Some(("text/html; charset=utf-8", driver.html.as_bytes()));
            }
            if path == driver.path {
                return Some(("application/javascript; charset=utf-8", driver.script.as_bytes()));
            }
        }
        asset(path).map(|item| (item.content_type, item.bytes))
    }

    fn new(scenario: PreviewScenario) -> Self {
        Self {
            fixture: FixtureData::load(),
            driver: None,
            scenario,
            state: Mutex::new(PreviewState::initial(scenario)),
            projects: Mutex::new(projects::ProjectsPreview::new(scenario)),
            work: Mutex::new(work::WorkPreview::new(scenario)),
            build: Mutex::new(build::BuildPreview::new(scenario)),
            changes: Mutex::new(changes::ChangesPreview::new(scenario)),
            voice: Mutex::default(),
        }
    }
}

struct BrowserFixture {
    path: String,
    script: String,
    html: String,
}

/// Loopback preview server for `eva-web`.
pub struct PreviewServer {
    listener: TcpListener,
    addr: SocketAddr,
    scenario: PreviewScenario,
}

/// Background handle that shuts down the preview server when dropped or stopped.
pub struct PreviewHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl PreviewHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PreviewHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl PreviewServer {
    /// Bind the preview server to a loopback address (e.g. `"127.0.0.1:8787"` or `"127.0.0.1:0"`).
    pub fn bind(addr: &str) -> io::Result<Self> {
        Self::bind_with_scenario(addr, PreviewScenario::Default)
    }

    /// Bind the preview server with an explicit [`PreviewScenario`].
    pub fn bind_with_scenario(addr: &str, scenario: PreviewScenario) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        let local = listener.local_addr()?;
        Ok(Self {
            listener,
            addr: local,
            scenario,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Run the server until the process exits.
    pub fn serve_forever(self) -> io::Result<()> {
        let ctx = Arc::new(ServerContext::new(self.scenario));
        for stream in self.listener.incoming() {
            match stream {
                Ok(stream) => {
                    let ctx = Arc::clone(&ctx);
                    thread::spawn(move || {
                        let _ = handle_connection(stream, &ctx);
                    });
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Start serving on a background thread (useful for automated tests).
    pub fn spawn(self) -> PreviewHandle {
        self.spawn_inner(None)
    }

    /// Load a browser test as a same-origin module after the real app.
    /// No proxy, inline script, HTTP configuration or change to the app CSP.
    pub fn spawn_with_driver(self, path: &str, script: String) -> PreviewHandle {
        assert!(self.addr.ip().is_loopback());
        let name = path.strip_prefix('/').and_then(|s| s.strip_suffix(".js")).expect("driver path");
        assert!(!name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'));
        assert!(asset(path).is_none());
        let index = std::str::from_utf8(asset("/").unwrap().bytes).unwrap();
        let tag = format!("    <script type=\"module\" src=\"{path}\"></script>\n  </body>");
        let html = index.replacen("  </body>", &tag, 1);
        assert_ne!(html, index, "missing preview fixture insertion point");
        self.spawn_inner(Some(BrowserFixture { path: path.into(), script, html }))
    }

    fn spawn_inner(self, driver: Option<BrowserFixture>) -> PreviewHandle {
        let addr = self.addr;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let ctx = Arc::new(ServerContext { driver, ..ServerContext::new(self.scenario) });
        let join = thread::spawn(move || {
            for stream in self.listener.incoming() {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    let ctx = Arc::clone(&ctx);
                    thread::spawn(move || {
                        let _ = handle_connection(stream, &ctx);
                    });
                }
            }
        });

        PreviewHandle {
            addr,
            stop,
            join: Some(join),
        }
    }
}

fn read_request(reader: &mut BufReader<TcpStream>) -> io::Result<Option<(String, Vec<u8>, bool)>> {
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(None);
    }

    let mut content_length: usize = 0;
    let mut keep_alive = false;
    let mut header_line = String::new();
    loop {
        header_line.clear();
        let n = reader.read_line(&mut header_line)?;
        if n == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
        if let Some((name, val)) = header_line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("connection") {
                keep_alive = val.trim().eq_ignore_ascii_case("keep-alive");
            } else if name.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(len) = val.trim().parse::<usize>() {
                    content_length = len.min(256 * 1024);
                }
            }
        }
    }

    let mut req_body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut req_body)?;
    }
    Ok(Some((request_line, req_body, keep_alive)))
}

fn handle_connection(mut stream: TcpStream, ctx: &ServerContext) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_nodelay(true);
    let mut reader = BufReader::new(stream.try_clone()?);
    // A cold page imports many modules. Reuse the browser's sockets for those
    // reads so a run of fresh previews doesn't exhaust Windows loopback ports.
    // API handlers and clients requesting close still get one response.
    let (request_line, req_body) = loop {
        let Some((line, body, reuse)) = read_request(&mut reader)? else {
            return Ok(());
        };
        if reuse && line.starts_with("GET ") && body.is_empty() {
            let target = line.split_whitespace().nth(1).unwrap_or("/");
            let path = target.split('?').next().unwrap_or(target);
            if !path.starts_with("/api/") {
                if let Some((kind, bytes)) = ctx.web_asset(path) {
                    response_bytes(&mut stream, "200 OK", kind, bytes, false, true)?;
                    continue;
                }
            }
        }
        break (line, body);
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");

    if method != "GET"
        && method != "HEAD"
        && method != "POST"
        && method != "PUT"
        && method != "DELETE"
        && method != "PATCH"
    {
        return write_json(
            &mut stream,
            "405 Method Not Allowed",
            &json!({"error": "Method not allowed"}),
            false,
        );
    }

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };

    let head_only = method == "HEAD";
    let is_get = method == "GET" || method == "HEAD";

    // --- Projects, folder picker, Work sessions, Build proofs, FreeHand connections ---
    if projects::handle(&mut stream, method, path, query, &req_body, &ctx.projects, &ctx.state)? {
        return Ok(());
    }
    let work_level = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).work_level.clone();
    let router_example = path == "/api/preview/openrouter-account";
    if method == "POST" && (router_example || path == "/api/local/model-router/provider") {
        let input = serde_json::from_slice(&req_body).unwrap_or(Value::Null);
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let (status, response) = model_connections::example(&mut st, &input, router_example);
        drop(st);
        return write_json(&mut stream, status, &response, false);
    }
    if path == "/api/local/model-router/openrouter/models" && method == "POST" {
        return write_json(&mut stream, "200 OK", &json!({
            "preview": true, "models": [
                {"id":"demo/coder","tools":true,"reasoning":true,"context":128000,"input_per_million":0.08,"output_per_million":0.10},
                {"id":"demo/writer","tools":false,"reasoning":false,"context":64000},
                {"id":"openrouter/free","tools":true,"reasoning":false,"context":128000,"input_per_million":0,"output_per_million":0}
            ]
        }), false);
    }
    if path == "/api/local/channels" {
        if !is_get {
            return write_json(
                &mut stream,
                "405 Method Not Allowed",
                &json!({"error":"Messaging examples are read-only."}),
                false,
            );
        }
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "preview":true, "can_connect":false, "legacy_telegram":false,
                "projects":[{"id":"orbit","name":"Orbit"}],
                "agents":[{"id":"eva","name":"Eva"},{"id":"scout","name":"Scout"}],
                "accounts":[
                    {"id":"example-bot","kind":"telegram","label":"Orbit updates",
                     "project_ids":["orbit"],"state":"ready","detail":"","peer_hint":""},
                    {"id":"example-number","kind":"whatsapp","label":"Project questions",
                     "project_ids":[],"state":"offline","detail":"","peer_hint":""}
                ]
            }),
            head_only,
        );
    }
    // Only a Mac has browsers of its own to offer.
    if ["/api/local/small-browser", "/api/local/sign-in-browser"].contains(&path) && method == "POST" {
        return write_json(&mut stream, "200 OK", &Value::Null, false);
    }
    if path == "/api/local/offline-checks" && method == "POST" {
        return write_json(&mut stream, "200 OK", &json!({
            "offline": true, "preview": true, "elapsed_ms": 42,
            "checks": [
                {"id":"edit_timeout","passed":true}, {"id":"deferred_write","passed":true},
                {"id":"folder_memory","passed":true}
            ]
        }), false);
    }
    if path == "/api/local/agent-profiles" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let (status, reply) = agent_profiles::update(&mut st, &req_body);
        return write_json(&mut stream, status, &reply, false);
    }
    if path == "/api/local/image-models" && (is_get || method == "POST") {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let (status, body) = model_menu::images(&mut st.model_menu, (!is_get).then_some(req_body.as_slice()));
        return write_json(&mut stream, status, &body, head_only);
    }
    if path == "/api/local/model-menu" && (is_get || method == "POST") {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let lanes = sample_lanes(ctx.scenario);
        let (status, body) = if is_get {
            ("200 OK", model_menu::view(&st, &lanes, query))
        } else {
            model_menu::change(&mut st, &lanes, &req_body)
        };
        return write_json(&mut stream, status, &body, head_only);
    }
    if path == "/api/preview/shared-model" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        return write_json(&mut stream, "200 OK", &model_connections::seed(&mut st), false);
    }
    if changes::handle(&mut stream, method, path, query, &req_body, &ctx.changes)? {
        return Ok(());
    }
    if work::handle(&mut stream, method, path, query, &req_body, &ctx.work, &ctx.projects, &work_level, &ctx.state)? {
        return Ok(());
    }
    if build::handle(&mut stream, method, path, query, &req_body, &ctx.build)? {
        return Ok(());
    }

    // --- Health ---
    if path == "/api/health" && is_get {
        let (phone_feature, order_feature, first_pick_feature) = {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.phone.feature, st.models.feature, st.models.first_pick_feature)
        };
        let mut features = vec![
            "chat_stream",
            "approvals_list",
            "routine_runs",
            "runs",
            "run_route",
            "factories",
            "look",
            "custom_routines",
            "plugins",
            "packs",
            "machines",
            "models",
            "templates",
            "personal_templates",
            "makers",
            "work_level",
        ];
        if phone_feature {
            features.push("phone_pairing");
        }
        if order_feature {
            features.push("model_order");
        }
        if first_pick_feature {
            features.push("run_route_first_pick");
        }
        features.push("run_start");
        features.push("run_reply");
        features.push("run_approval_changes");
        features.push("freehand");
        features.push("questions");
        features.push("terminal");
        features.push("mcp_server");
        features.push("plugin_crud");
        features.push("session_tool_allows");
        features.push("projects");
        features.push("work_sessions");
        features.push("today");
        features.push("chat_stop");
        features.push("freehand_connection_switch");
        features.push("proofs");
        features.push("model_connections");
        features.push("model_menu");
        features.push("offline_checks");
        features.push("machine_add");
        features.push("computers");
        features.push("chat_plugin_scope");
        features.push("native_tool_scope");
        features.push("chat_schedule");
        features.push("native_agent_routes");
        features.push("native_project_tools");
        features.push("native_task_keywords");
        features.push("vendor_chat_plugins");
        features.push("memory_consolidation");
        features.push("paired_project_memory");
        features.push("pi_chat_signin");
        features.push("openrouter_models");
        features.push("plugin_project_access");
        features.push("desktop_review");
        features.push("omp_work_plugins");
        features.push("chat_channels");
        features.push("asking_off");
        features.push("native_project_access");
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "service": "eva-web-preview",
                "version": env!("CARGO_PKG_VERSION"),
                "bearer_auth_enforced": false,
                "status": "ok",
                "provider_presets": preview_provider_presets(),
                "features": features
            }),
            head_only,
        );
    }

    // --- Runs & Overview ---
    if path == "/api/today" && is_get {
        let work = ctx.work.lock().unwrap_or_else(|e| e.into_inner());
        let ((sessions, needs_you), open_work) = (work.today(), work.open_work());
        drop(work);
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let pending = st.approvals.iter().filter(|a| a["status"] == "pending").count();
        let mut tool_counts = std::collections::BTreeMap::new();
        for (dot, thread, _) in st.pending_tools() {
            *tool_counts.entry((dot, thread)).or_insert(0) += 1;
        }
        let tools: Vec<_> = tool_counts.into_iter().map(|((dot, thread), count)| {
            json!({"dot_id":dot, "thread_id":thread, "count":count})
        }).collect();
        let mut threads = std::collections::BTreeMap::new();
        for b in &st.pending_questions {
            let key = (b["dot_id"].as_str().unwrap_or("eva"), b["thread_id"].as_str().unwrap_or(""));
            *threads.entry(key).or_insert(0) += b["questions"].as_array().map_or(0, Vec::len);
        }
        let questions: Vec<_> = threads.into_iter().map(|((dot, thread), count)| {
            json!({"dot_id":dot, "thread_id":thread, "count":count})
        }).collect();
        let runs: Vec<Value> = preview_runs(&ctx.fixture, &st).iter()
            .filter(|r| r["machine"].is_null())
            .map(|r| json!({"id": r["id"], "state": r["state"], "stage": r["stage"]["id"]}))
            .collect();
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "preview": true, "pending": pending, "runs": runs, "runs_age_seconds": 0,
                "question_threads": questions, "approval_threads": tools,
                "sessions": sessions, "needs_you": needs_you, "open_work": open_work,
                "routine_runs": [{"id": "run-rt-101", "name": "Morning briefing", "outcome": "done"}],
                "custom_routines_enabled": true
            }),
            head_only,
        );
    }
    if path == "/api/this-computer/permissions" && is_get {
        let on = |id: &str, name: &str, why: &str| json!({"id": id, "name": name, "why": why, "state": "on", "needed": true, "button": null});
        return write_json(&mut stream, "200 OK", &json!({
            "permissions": [
                on("notifications", "Notifications", "Tells you when something waits for you or is done."),
                on("start_at_sign_in", "Start when you sign in", "Routines and messages from your phone work without opening Eva first."),
                {"id": "microphone", "name": "Microphone", "why": "macOS asks when you press the microphone in a message box for the first time.", "state": "not_asked", "needed": false, "button": null},
            ],
            "at_first_use": null, "here": true
        }), head_only);
    }
    if path == "/api/settings/web-search" && is_get {
        return write_json(&mut stream, "200 OK", &json!({
            "enabled": true,
            "sources": "auto",
            "searxng_url": "",
            "order": ["DuckDuckGo", "Parallel", "Keenable", "Exa"],
            "known": [
                { "id": "searxng", "title": "SearXNG", "own": true, "ready": false },
                { "id": "firecrawl", "title": "Firecrawl", "own": true, "ready": false },
                { "id": "duckduckgo", "title": "DuckDuckGo", "own": false, "ready": true },
                { "id": "parallel", "title": "Parallel", "own": false, "ready": true },
                { "id": "keenable", "title": "Keenable", "own": false, "ready": true },
                { "id": "exa", "title": "Exa", "own": false, "ready": true }
            ],
            "problem": null
        }), head_only);
    }
    if path == "/api/local/work-copies" && is_get {
        return write_json(&mut stream, "200 OK", &json!({ "copies": [], "total_bytes": 0 }), head_only);
    }
    if path == "/api/today/details" && is_get {
        let proofs = ctx.build.lock().unwrap_or_else(|e| e.into_inner()).today_proofs();
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let routines: Vec<_> = st.routines.iter().map(|r| json!({
            "id":r["id"], "name":r["name"], "enabled":r["enabled"], "next_run_at":r["next_run_at"],
            "last_run": r["last_run"].as_object().map(|o| json!({"outcome":o.get("outcome")}))
        })).collect();
        return write_json(&mut stream, "200 OK", &json!({
            "proofs": proofs, "routines": routines, "custom_routines_enabled": true
        }), head_only);
    }
    if path == "/api/runs" && is_get {
        let (machines, runs): (Vec<String>, Vec<Value>) = {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.machines
                    .iter()
                    .filter_map(|m| m["name"].as_str().map(str::to_string))
                    .collect(),
                preview_runs(&ctx.fixture, &st),
            )
        };
        return write_json(
            &mut stream,
            "200 OK",
            &runs_list_json(&ctx.fixture, &runs, query, &machines),
            head_only,
        );
    }

    // --- Starting a run from the "New run" form (/api/wb/launch) ---
    if path == "/api/wb/launch" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let (status, body) = match launch_preview_run(&ctx.fixture, &mut st, &req_body) {
            Ok(body) => ("200 OK", body),
            Err(refusal) => refusal,
        };
        return write_json(&mut stream, status, &body, false);
    }

    if path == "/api/agents" && (method == "GET" || method == "HEAD") {
        let body = json!({
            "dots": preview_dots_json(), "agent_settings": {}, "level": "balanced",
            "life": {
                "eva": {
                    "waiting": 1,
                    "chat": { "thread_id": "main", "title": "Plan the week", "at": "2026-12-03T09:00:00Z" }
                },
                "scout": { "routine": { "id": "morning", "name": "Morning briefing", "at": "2099-01-04T08:00:00Z" } }
            },
            "machines": [], "linux": false
        });
        return write_json(&mut stream, "200 OK", &body, head_only);
    }
    if path == "/api/agents/setup" && matches!(method, "GET" | "HEAD") {
        return write_json(&mut stream, "200 OK", &json!({"agents":{},"routines":{}}), head_only);
    }
    if path == "/api/agents/setup" && method == "POST" {
        let place = json!({"agent":"eva","thread":"","name":"this setup"});
        return write_json(&mut stream, "200 OK", &place, head_only);
    }
    if path == "/api/agents/usage" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        let days = match input["days"].as_u64() {
            Some(7) => 7,
            Some(90) => 90,
            _ => 30,
        };
        let mut daily = serde_json::Map::new();
        let mut turns = 0;
        for i in 90 - days..90 {
            let (month, day) = match i {
                0..31 => (1, i + 1),
                31..59 => (2, i - 30),
                _ => (3, i - 58),
            };
            let n = (i * 13 + 4) % 8;
            turns += n;
            daily.insert(format!("2026-{month:02}-{day:02}"), json!({
                "turns": n, "replies": 2*n, "measured": 2*n,
                "incoming": n*950, "outgoing": n*231,
            }));
        }
        let body = json!({
            "daily":daily, "models":[["Example model",turns]],
            "skills":[["project-review",days/4]],"outcomes":{"done":turns}
        });
        return write_json(&mut stream, "200 OK", &body, head_only);
    }
    if path.starts_with("/api/agents/") && path.ends_with("/history") && method == "POST" {
        let body = json!({"hits":[{
            "id":1, "thread":"example", "when":"2026-02-20T14:00:00Z", "sender":"assistant",
            "title":"Prepare a project review",
            "text":"Check the working tree, run the focused tests and review the changes against the acceptance criteria. Record which checks passed and which checks need a second look."
        }]});
        return write_json(&mut stream, "200 OK", &body, head_only);
    }
    if path.starts_with("/api/agents/") && path.ends_with("/memory") && method == "POST" {
        return write_json(&mut stream, "200 OK", &json!({"revision":0,"memory":{"preferences":"","facts":""}}), head_only);
    }
    if path == "/api/market" && (method == "GET" || method == "HEAD") {
        let skills = preview_starter_skills();
        let body = json!({"skills": skills, "kits": local_kits_json("preview")["kits"]});
        return write_json(&mut stream, "200 OK", &body, head_only);
    }
    if path == "/api/own-skills" && (method == "GET" || method == "HEAD") {
        return write_json(&mut stream, "200 OK", &own_skills_json(), head_only);
    }
    if path == "/api/overview" && (method == "GET" || method == "HEAD") {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        return write_json(
            &mut stream,
            "200 OK",
            &overview_json(&ctx.fixture, &st),
            head_only,
        );
    }

    // --- Workbench route (/api/workbench/route) ---
    if path == "/api/workbench/route" {
        if method == "GET" || method == "HEAD" {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            return write_json(&mut stream, "200 OK", &workbench_route_json(&st), head_only);
        }
        if method == "PUT" {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let (status, body) = match put_workbench_route(&mut st, &req_body) {
                Ok(()) => ("200 OK", workbench_route_json(&st)),
                Err(refusal) => refusal,
            };
            return write_json(&mut stream, status, &body, false);
        }
    }

    // --- Model order (/api/models/order): the owner's order laid over the file's, changed while Eva runs ---
    if path == "/api/models/order" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.models.feature {
            return write_json(&mut stream, "404 Not Found", &json!({ "error": "Not found" }), head_only);
        }
        if is_get {
            return write_json(&mut stream, "200 OK", &model_order_json(ctx.scenario, &st.models), head_only);
        }
        if method == "PUT" {
            let (status, body) = match put_model_order(ctx.scenario, &mut st.models, &req_body) {
                Ok(()) => ("200 OK", model_order_json(ctx.scenario, &st.models)),
                Err(refusal) => refusal,
            };
            return write_json(&mut stream, status, &body, false);
        }
        if method == "DELETE" {
            if st.models.fail_storage {
                return write_json(&mut stream, "500 Internal Server Error", &order_storage_error(), false);
            }
            st.models.stored = false;
            st.models.order.clear();
            st.models.off.clear();
            st.models.changed_at = None;
            return write_json(&mut stream, "200 OK", &model_order_json(ctx.scenario, &st.models), false);
        }
    }

    // Preview only: stands in for an older Eva without the model order or the first pick (`feature`,
    // `first_pick_feature`), a model whose key is missing (`not_ready`), a full disk
    // (`fail_storage`) and a server without Antigravity (`agy_installed`).
    if path == "/api/preview/model-order" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(on) = parsed["feature"].as_bool() {
            st.models.feature = on;
        }
        if let Some(on) = parsed["first_pick_feature"].as_bool() {
            st.models.first_pick_feature = on;
        }
        if let Some(on) = parsed["fail_storage"].as_bool() {
            st.models.fail_storage = on;
        }
        if let Some(on) = parsed["agy_installed"].as_bool() {
            st.route_agy_installed = on;
        }
        if let Some(map) = parsed["not_ready"].as_object() {
            st.models.not_ready = map
                .iter()
                .filter_map(|(id, why)| why.as_str().map(|w| (id.clone(), w.to_string())))
                .collect();
        }
        return write_json(&mut stream, "200 OK", &json!({ "ok": true }), false);
    }

    if path == "/api/video" && (is_get || method == "PUT") {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let change: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        if let Some(on) = change["on"].as_bool() {
            st.video.0 = on;
        }
        if let Some(watcher) = change["watcher"].as_str() {
            st.video.1 = watcher.to_string();
        }
        let name = (st.video.1 == "lane-cloud").then_some("Example cloud model");
        let body = json!({"on": st.video.0, "watcher": st.video.1, "watcher_name": name, "tools": true, "ffmpeg": true,
            "models": [{"id": "lane-cloud", "name": "Example cloud model"}], "words": null, "notes": 1});
        return write_json(&mut stream, "200 OK", &body, head_only);
    }

    // --- Safety level (/api/local/work-level): lowering works from here, raising only at the computer ---
    if path == "/api/local/work-level" {
        if is_get {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            return write_json(&mut stream, "200 OK", &work_level_json(&st), head_only);
        }
        if method == "PUT" {
            let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
            let wanted = parsed["level"].as_str().unwrap_or("").trim().to_ascii_lowercase();
            let Some(wanted_rank) = work_level_rank(&wanted) else {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({
                        "error": "Choose one of these levels: safe, balanced, turbo.",
                        "code": "unknown_level"
                    }),
                    false,
                );
            };
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let current_rank = work_level_rank(&st.work_level).unwrap_or(0);
            if wanted_rank > current_rank {
                let command = format!("eva level {wanted}");
                return write_json(
                    &mut stream,
                    "403 Forbidden",
                    &json!({
                        "error": format!("A higher level can only be switched on at the computer Eva runs on. Run: {command}"),
                        "code": "raise_on_computer",
                        "command": command
                    }),
                    false,
                );
            }
            set_preview_work_level(&mut st, &wanted, "app");
            return write_json(&mut stream, "200 OK", &work_level_json(&st), false);
        }
    }

    // --- Phone pairing (/api/local/phone/pair): a one-time code the iPhone app scans ---
    if path == "/api/local/phone/pair" {
        let now = unix_now();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.phone.waiting_until.is_some_and(|until| until <= now) {
            st.phone.waiting_until = None;
        }
        if is_get {
            return write_json(&mut stream, "200 OK", &phone_status_json(&st.phone), head_only);
        }
        if method == "POST" {
            if !st.phone.reachable {
                st.phone.waiting_until = None;
                return write_json(&mut stream, "200 OK", &phone_unreachable_json(), false);
            }
            let until = now + PHONE_CODE_SECONDS;
            st.phone.waiting_until = Some(until);
            return write_json(&mut stream, "200 OK", &phone_start_json(until), false);
        }
        if method == "DELETE" {
            let cancelled = st.phone.waiting_until.take().is_some();
            return write_json(&mut stream, "200 OK", &json!({ "cancelled": cancelled }), false);
        }
    }

    // Preview only: stands in for the iPhone app scanning the code (`device_name`; with
    // `"kind": "browser"` for a browser that connected instead), or for an older or unreachable
    // Eva (`feature`, `reachable`), so tests can drive the Phone panel.
    if path == "/api/preview/phone" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(on) = parsed["feature"].as_bool() {
            st.phone.feature = on;
        }
        if let Some(on) = parsed["reachable"].as_bool() {
            st.phone.reachable = on;
        }
        if let Some(device) = parsed["device_name"].as_str() {
            if st.phone.waiting_until.take().is_none() {
                return write_json(
                    &mut stream,
                    "410 Gone",
                    &json!({ "error": "No code is waiting, or it ran out. Show a new code at the computer." }),
                    false,
                );
            }
            // `kind` says what connected: a phone unless the caller says "browser".
            let kind = if parsed["kind"].as_str() == Some("browser") {
                "browser"
            } else {
                "phone"
            };
            st.phone.last_claim = Some(json!({
                "device_name": device,
                "kind": kind,
                "at": rfc3339_utc(unix_now())
            }));
        }
        return write_json(&mut stream, "200 OK", &phone_status_json(&st.phone), false);
    }

    // Preview only: stands in for running `eva level <name>` at the computer, so tests can raise the level.
    if path == "/api/preview/work-level" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let wanted = parsed["level"].as_str().unwrap_or("").trim().to_ascii_lowercase();
        if work_level_rank(&wanted).is_none() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Choose one of these levels: safe, balanced, turbo.", "code": "unknown_level" }),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        set_preview_work_level(&mut st, &wanted, "computer");
        return write_json(&mut stream, "200 OK", &work_level_json(&st), false);
    }

    if let Some(id) = path.strip_prefix("/api/runs/") {
        if let (Some(run_id), true) = (id.strip_suffix("/reply"), method == "POST") {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let (status, body) = match reply_preview_run(&ctx.fixture, &mut st, run_id, &req_body) {
                Ok(body) => ("200 OK", body),
                Err(refusal) => refusal,
            };
            return write_json(&mut stream, status, &body, false);
        }
        if is_get {
            if !id.is_empty() && !id.contains('/') {
                let runs = {
                    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    preview_runs(&ctx.fixture, &st)
                };
                if let Some(run) = runs.iter().find(|r| r["id"].as_str() == Some(id)) {
                    return write_json(&mut stream, "200 OK", &json!({ "run": run }), head_only);
                }
            }
            return write_json(
                &mut stream,
                "404 Not Found",
                &json!({"error": "There is no run with that id."}),
                head_only,
            );
        }
    }

    // --- Dots chat routes (/api/dots/{id}/...) ---
    if let Some(rest) = path.strip_prefix("/api/dots/") {
        if let Some((dot_id, sub)) = rest.split_once('/') {
            match (method, sub) {
                ("GET" | "HEAD", "threads") => {
                    let body = threads::list(ctx, dot_id, query);
                    return write_json(&mut stream, "200 OK", &body, head_only);
                }
                ("POST", "threads") => {
                    let (status, body) = threads::save(ctx, dot_id, None, &req_body);
                    return write_json(&mut stream, status, &body, false);
                }
                ("DELETE", path) if path.starts_with("threads/") => {
                    let (status, body) = threads::delete(ctx, dot_id, &percent_decode(&path["threads/".len()..]));
                    return write_json(&mut stream, status, &body, false);
                }
                ("POST", path) if path.starts_with("threads/") && path.ends_with("/restore") => {
                    let id = percent_decode(&path["threads/".len()..path.len() - "/restore".len()]);
                    let (status, body) = threads::restore(ctx, dot_id, &id);
                    return write_json(&mut stream, status, &body, false);
                }
                ("GET", "chat/search") => {
                    let body = threads::search(ctx, dot_id, &query_param(query, "q").unwrap_or_default());
                    return write_json(&mut stream, "200 OK", &body, false);
                }
                ("POST", "chat/files") => {
                    let name = query_param(query, "name").unwrap_or_default();
                    return write_json(&mut stream, "200 OK", &threads::save_file(ctx, &name, &req_body), false);
                }
                ("GET", path) if path.starts_with("chat/files/") && path.ends_with("/preview") => {
                    return write_response(&mut stream, "200 OK", "image/png", PREVIEW_PNG_1X1, false);
                }
                ("GET", path) if path.starts_with("chat/files/") => {
                    let file = threads::file(ctx, &path["chat/files/".len()..]);
                    return match file {
                        Some((kind, bytes)) => write_response(&mut stream, "200 OK", &kind, &bytes, false),
                        None => write_json(&mut stream, "404 Not Found", &json!({"error":"This file is no longer saved."}), false),
                    };
                }
                ("PATCH", path) if path.starts_with("threads/") => {
                    let id = percent_decode(&path["threads/".len()..]);
                    let (status, body) = threads::save(ctx, dot_id, Some(&id), &req_body);
                    return write_json(&mut stream, status, &body, false);
                }
                ("GET" | "HEAD", "messages") => {
                    let thread_id = query_param(query, "thread_id").unwrap_or_default();
                    let separate = query_param(query, "notices").as_deref() == Some("separate");
                    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    let mut msgs: Vec<Value> = st
                        .messages
                        .iter()
                        .filter(|m| {
                            m["dot_id"].as_str() == Some(dot_id)
                                && m["thread_id"].as_str() == Some(thread_id.as_str())
                        })
                        .cloned()
                        .collect();
                    if !separate {
                        msgs.iter_mut().for_each(notices_in_text);
                    }
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "dot_id": dot_id,
                            "thread_id": thread_id,
                            "messages": msgs
                        }),
                        head_only,
                    );
                }
                ("GET" | "HEAD", "activity") => {
                    let thread_id = query_param(query, "thread_id").unwrap_or_default();
                    let state = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    let activity = state.pending_tools()
                        .find(|(dot, thread, _)| *dot == dot_id && *thread == thread_id)
                        .map(|(_, _, id)| json!({"state": "approval", "approval_id": id}));
                    drop(state);
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "dot_id": dot_id,
                            "thread_id": thread_id,
                            "running": activity.is_some(),
                            "activity": activity
                        }),
                        head_only,
                    );
                }
                ("GET", "chat/live") => {
                    // The preview answers within one request, so no answer is ever left running.
                    let head = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\n\
                        Content-Security-Policy: {CSP}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n");
                    stream.write_all(head.as_bytes())?;
                    return write_sse_event(&mut stream, "idle", &json!({ "running": false }));
                }
                ("GET" | "HEAD", "session-allows") => {
                    let thread_id = query_param(query, "thread_id").unwrap_or_default();
                    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    let allows = st
                        .session_allows
                        .get(&(dot_id.to_string(), thread_id.clone()))
                        .cloned()
                        .unwrap_or_default();
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "dot_id": dot_id,
                            "thread_id": thread_id,
                            "allows": allows
                        }),
                        head_only,
                    );
                }
                ("DELETE", "session-allows") => {
                    let thread_id = query_param(query, "thread_id").unwrap_or_default();
                    let allow_key = query_param(query, "allow_key")
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    let map_key = (dot_id.to_string(), thread_id.clone());
                    let cleared = if let Some(target_key) = allow_key.as_deref() {
                        if let Some(list) = st.session_allows.get_mut(&map_key) {
                            let before = list.len();
                            list.retain(|entry| entry["allow_key"].as_str() != Some(target_key));
                            let removed = before.saturating_sub(list.len());
                            if list.is_empty() {
                                st.session_allows.remove(&map_key);
                            }
                            removed
                        } else {
                            0
                        }
                    } else {
                        st.session_allows
                            .remove(&map_key)
                            .map(|v| v.len())
                            .unwrap_or(0)
                    };
                    let remaining = st.session_allows.get(&map_key).cloned().unwrap_or_default();
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "ok": true,
                            "dot_id": dot_id,
                            "thread_id": thread_id,
                            "cleared": cleared,
                            "allows": remaining
                        }),
                        false,
                    );
                }
                ("POST", "chat" | "chat/routed") => {
                    let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                    let user_text = input["message"].as_str().unwrap_or("").trim().to_string();
                    if user_text.is_empty() && input["files"].as_array().is_none_or(Vec::is_empty) {
                        return write_json(
                            &mut stream,
                            "400 Bad Request",
                            &json!({"error": "Empty message"}),
                            false,
                        );
                    }
                    let thread_id = input["thread_id"].as_str().unwrap_or("th-main").to_string();
                    let separate_notices = input["notices"].as_str() == Some("separate");
                    let saved = record_canned_turn(ctx, dot_id, &thread_id, &user_text, separate_notices, &input);
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({ "reply": saved, "adc_needs_reauth": false }),
                        false,
                    );
                }
                ("POST", "chat/stream" | "chat/routed/stream") => {
                    let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                    let user_text = input["message"].as_str().unwrap_or("").trim().to_string();
                    if user_text.is_empty() && input["files"].as_array().is_none_or(Vec::is_empty) {
                        return write_json(
                            &mut stream,
                            "400 Bad Request",
                            &json!({"error": "Empty message"}),
                            false,
                        );
                    }
                    let thread_id = input["thread_id"].as_str().unwrap_or("th-main").to_string();
                    let separate_notices = input["notices"].as_str() == Some("separate");
                    let _pending = threads::plugin_turn(ctx, dot_id, &thread_id, &input);
                    return stream_canned_chat(
                        &mut stream,
                        ctx,
                        dot_id,
                        &thread_id,
                        &user_text,
                        separate_notices,
                        &input,
                    );
                }
                ("POST", "stop") => {
                    let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                    let thread_id = input["thread_id"]
                        .as_str()
                        .or_else(|| query_param(query, "thread_id").as_deref().map(|_| ""))
                        .unwrap_or("");
                    let thread_id = if thread_id.is_empty() {
                        query_param(query, "thread_id").unwrap_or_default()
                    } else {
                        thread_id.to_string()
                    };
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "ok": true,
                            "dot_id": dot_id,
                            "thread_id": thread_id,
                            "stopped": ["turn-preview-1"],
                            "stopped_count": 1,
                        }),
                        false,
                    );
                }
                _ => {}
            }
        }
    }

    // --- Approvals ---
    if path == "/api/approvals" && is_get {
        let status_filter = query_param(query, "status").unwrap_or_else(|| "pending".to_string());
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let cards: Vec<Value> = match status_filter.to_ascii_lowercase().as_str() {
            "" | "pending" => st
                .approvals
                .iter()
                .filter(|a| a["status"].as_str() == Some("pending"))
                .cloned()
                .collect(),
            "all" => st.approvals.clone(),
            other => {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({"error": format!("Unknown status `{other}` (expected pending|all)")}),
                    head_only,
                );
            }
        };
        let pending = cards
            .iter()
            .filter(|a| a["status"].as_str() == Some("pending"))
            .count();
        return write_json(
            &mut stream,
            "200 OK",
            &json!({ "approvals": cards, "pending": pending }),
            head_only,
        );
    }

    if let Some(rest) = path.strip_prefix("/api/approvals/") {
        if is_get && !rest.is_empty() && !rest.contains('/') {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(card) = st.approvals.iter().find(|a| a["id"].as_str() == Some(rest)) {
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "approval": card }),
                    head_only,
                );
            }
            return write_json(
                &mut stream,
                "404 Not Found",
                &json!({"error": "Approval card not found"}),
                head_only,
            );
        }
        if let Some(card_id) = rest.strip_suffix("/decide") {
            if method == "POST" && !card_id.is_empty() && !card_id.contains('/') {
                let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let decision = input["decision"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let note = input["note"]
                    .as_str()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let allow_session_requested = input["allow_session"].as_bool().unwrap_or(false)
                    || input["scope"]
                        .as_str()
                        .is_some_and(|s| s.trim().eq_ignore_ascii_case("session"));
                let approve = match decision.as_str() {
                    "approve" => true,
                    "decline" | "reject" => false,
                    other => {
                        return write_json(
                            &mut stream,
                            "400 Bad Request",
                            &json!({"error": format!("decision must be approve or decline (got `{other}`)")}),
                            false,
                        );
                    }
                };
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                // A run's changed folder and agent, checked before anything is decided.
                let changes = match st.approvals.iter().find(|a| a["id"].as_str() == Some(card_id)) {
                    Some(card) if approve && card["status"] == "pending" => {
                        match preview_run_changes(&st, card, &input["overrides"]) {
                            Ok(c) => c,
                            Err((status, code, sentence)) => {
                                return write_json(&mut stream, status, &json!({ "ok": false, "code": code, "error": sentence }), false);
                            }
                        }
                    }
                    _ => None,
                };
                let (updated, session_allow_record) = {
                    let Some(card) = st
                        .approvals
                        .iter_mut()
                        .find(|a| a["id"].as_str() == Some(card_id))
                    else {
                        return write_json(
                            &mut stream,
                            "404 Not Found",
                            &json!({"error": "Approval card not found"}),
                            false,
                        );
                    };
                    if let Some((repo, profile)) = &changes {
                        let mut payload: Value = card["action_payload_json"].as_str().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(Value::Null);
                        let name = repo.rsplit('/').next().unwrap_or(repo).to_string();
                        let task = payload["run"]["task"].as_str().unwrap_or("").to_string();
                        let workflow = payload["run"]["workflow"].as_str().unwrap_or("").to_string();
                        let title = format!("Start a Workbench run in {name}");
                        let body = format!(
                            "Repository: {name} ({repo})\nAgent: {}\nWorkflow: {workflow}\nTask: {task}\nYou changed {} before approving.",
                            preview_profile_label(profile),
                            match (*repo != payload["run"]["repo"], *profile != payload["run"]["profile"]) {
                                (true, true) => "the folder and the agent",
                                (true, false) => "the folder",
                                _ => "the agent",
                            }
                        );
                        payload["summary"] = json!(title);
                        payload["detail"] = json!(body);
                        payload["run"]["repo"] = json!(repo);
                        payload["run"]["profile"] = json!(profile);
                        card["title"] = json!(title);
                        card["body"] = json!(body);
                        card["action_payload_json"] = json!(payload.to_string());
                    }
                    let session_allow_record = if approve
                        && allow_session_requested
                        && card["kind"].as_str() == Some("harness_tool")
                    {
                        let payload_val: Value = match &card["action_payload_json"] {
                            Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
                            v @ Value::Object(_) => v.clone(),
                            _ => Value::Null,
                        };
                        let person_only = payload_val["screen"]["robot"].is_string();
                        let key = (!person_only)
                            .then(|| {
                                payload_val["session_allow_key"]
                                    .as_str()
                                    .map(str::trim)
                                    .filter(|s| {
                                        !s.is_empty()
                                            && !is_legacy_builtin_allow_key(s)
                                            && !s.starts_with("scoped:")
                                    })
                                    .map(str::to_string)
                            })
                            .flatten();
                        key.and_then(|raw_key| {
                            let raw_label = payload_val["session_allow_label"]
                                .as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty() && !s.starts_with("scoped:"))
                                .map(str::to_string);
                            let (allow_key, label) = if raw_key == SCOPED_CARD_KEY {
                                let label = raw_label?;
                                (preview_scoped_allow_key(&label), label)
                            } else {
                                let label = raw_label.unwrap_or_else(|| raw_key.clone());
                                (raw_key, label)
                            };
                            let dot = payload_val["dot_id"]
                                .as_str()
                                .or_else(|| card["source_dot"].as_str())
                                .unwrap_or("eva")
                                .trim()
                                .to_string();
                            let tid = payload_val["thread_id"]
                                .as_str()
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            Some((dot, tid, allow_key, label))
                        })
                    } else {
                        None
                    };
                    let new_status = if approve { "approved" } else { "declined" };
                    let decision_word = if approve { "approve" } else { "decline" };
                    card["status"] = json!(new_status);
                    card["decided_at"] = json!("2026-12-03T16:41:00Z");
                    card["decision_note"] = match note {
                        Some(n) => json!(n),
                        None if session_allow_record.is_some() => json!("Allowed for this chat"),
                        None => Value::Null,
                    };
                    card["decided_by"] = json!("local-owner");
                    card["decided_via"] = json!("web");
                    if let Some(exec) = card.get_mut("execution").and_then(Value::as_object_mut) {
                        exec.insert("state".into(), json!("done"));
                        exec.insert("label".into(), json!("Done"));
                        exec.insert("decision".into(), json!(decision_word));
                        exec.insert("decided_by".into(), json!("local-owner"));
                        exec.insert("decided_via".into(), json!("web"));
                        exec.insert("decided_at".into(), json!("2026-12-03T16:41:00Z"));
                    }
                    (card.clone(), session_allow_record)
                };
                let new_status = if approve { "approved" } else { "declined" };
                let mut resp = json!({
                    "ok": true,
                    "status": new_status,
                    "card": updated,
                    "execution": updated["execution"].clone(),
                });
                if let Some((dot, tid, allow_key, label)) = session_allow_record {
                    let list = st.session_allows.entry((dot, tid)).or_default();
                    list.retain(|entry| entry["allow_key"].as_str() != Some(allow_key.as_str()));
                    list.push(json!({
                        "allow_key": allow_key,
                        "label": label,
                        "created_at": "2026-12-03T16:41:00Z",
                    }));
                    if let Some(obj) = resp.as_object_mut() {
                        obj.insert("session_allowed".into(), json!(true));
                        obj.insert("session_allow_key".into(), json!(allow_key));
                        obj.insert("session_allow_label".into(), json!(label));
                    }
                }
                return write_json(&mut stream, "200 OK", &resp, false);
            }
        }
    }

    // --- Carry a chat over (POST /api/local/sessions/carry) ---
    if method == "POST" && path == "/api/local/sessions/carry" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let folder = input["folder"].as_str().unwrap_or("").trim();
        let id = input["id"].as_str().unwrap_or("").trim();
        if folder.is_empty()
            || folder.contains("does-not-exist")
            || folder.contains("nonexistent")
            || folder.contains("missing")
        {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Choose an existing folder.",
                    "code": "bad_request"
                }),
                false,
            );
        }
        if id.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Choose a chat to bring along.",
                    "code": "bad_request"
                }),
                false,
            );
        }
        let sessions = preview_sessions_list();
        let Some(found) = sessions.iter().find(|s| s["id"].as_str() == Some(id)) else {
            return write_json(
                &mut stream,
                "404 Not Found",
                &json!({
                    "error": "That chat could not be found in this folder.",
                    "code": "not_found"
                }),
                false,
            );
        };
        let short_id = &id[..id.len().min(12)];
        let turns = found["turns"].as_u64().unwrap_or(2);
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "id": format!("carry-{short_id}"),
                "source_tool": found["tool"],
                "source_title": found["title"],
                "message_count": turns * 2,
                "continue_command": format!("eva history resume carry-{short_id}")
            }),
            false,
        );
    }

    // --- Coding sessions detail, end, resume (/api/local/sessions/{id}*) ---
    if let Some(rest) = path.strip_prefix("/api/local/sessions/") {
        if rest != "carry" {
            if let Some(raw_id) = rest.strip_suffix("/end") {
                if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                    let id = percent_decode(raw_id);
                    let sessions = preview_sessions_list();
                    if !sessions.iter().any(|s| s["id"].as_str() == Some(id.as_str())) {
                        return write_json(
                            &mut stream,
                            "404 Not Found",
                            &json!({
                                "error": format!("No coding session with id '{id}'."),
                                "code": "not_found"
                            }),
                            false,
                        );
                    }
                    let ended_at = "2026-12-03T16:45:00Z".to_string();
                    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.ended_sessions.insert(id.clone(), ended_at.clone());
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "id": id,
                            "ended": true,
                            "ended_at": ended_at
                        }),
                        false,
                    );
                }
            } else if let Some(raw_id) = rest.strip_suffix("/resume") {
                if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                    let id = percent_decode(raw_id);
                    let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                    let folder = input["folder"]
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("/home/user/demo-repo")
                        .to_string();
                    let sessions = preview_sessions_list();
                    let Some(found) = sessions.iter().find(|s| s["id"].as_str() == Some(id.as_str())) else {
                        return write_json(
                            &mut stream,
                            "404 Not Found",
                            &json!({
                                "error": format!("No coding session with id '{id}'."),
                                "code": "not_found"
                            }),
                            false,
                        );
                    };
                    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    let cleared_ended = st.ended_sessions.remove(&id).is_some();
                    let tool = found["tool"].as_str().unwrap_or("claude-code");
                    let command = found["command"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("{tool} --resume {id}"));
                    let args: Vec<String> = command.split_whitespace().map(str::to_string).collect();
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "id": id,
                            "tool": tool,
                            "harness": tool,
                            "folder": folder,
                            "title": found["title"],
                            "command": command,
                            "args": args,
                            "ended": false,
                            "ended_at": null,
                            "cleared_ended": cleared_ended
                        }),
                        false,
                    );
                }
            } else if is_get && !rest.is_empty() && !rest.contains('/') {
                let id = percent_decode(rest);
                let folder = query_param(query, "folder")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "/home/user/demo-repo".to_string());
                let sessions = preview_sessions_list();
                let Some(found) = sessions.iter().find(|s| s["id"].as_str() == Some(id.as_str())) else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({
                            "error": format!("No coding session with id '{id}'."),
                            "code": "not_found"
                        }),
                        head_only,
                    );
                };
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let ended_at = st.ended_sessions.get(&id).cloned();
                let turns = preview_session_turns(&id);
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({
                        "id": found["id"],
                        "tool": found["tool"],
                        "harness": found["harness"],
                        "store": found["store"],
                        "folder": folder,
                        "title": found["title"],
                        "when": found["when"],
                        "date": found["date"],
                        "updated": found["updated"],
                        "command": found["command"],
                        "ended": ended_at.is_some(),
                        "ended_at": ended_at,
                        "total_turns": turns.len(),
                        "turns": turns
                    }),
                    head_only,
                );
            }
        }
    }

    // --- Custom MCP servers (/api/local/mcp-servers*) ---
    if path == "/api/local/mcp-servers" {
        if is_get {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let checked_at = format!("2026-12-03T16:40:{:02}Z", (st.local_checks % 60));
            return write_json(
                &mut stream,
                "200 OK",
                &json!({
                    "checked_at": checked_at,
                    "servers": st.custom_mcp_servers
                }),
                head_only,
            );
        }
        if method == "POST" {
            let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
            let id = input["id"].as_str().unwrap_or("").trim().to_string();
            let name = input["name"].as_str().unwrap_or("").trim().to_string();
            let transport = input.get("transport").cloned().unwrap_or(Value::Null);
            if id.is_empty() || name.is_empty() || !transport.is_object() {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({
                        "error": "Provide id, name, and transport.",
                        "code": "bad_request"
                    }),
                    false,
                );
            }
            let kind = transport["kind"].as_str().unwrap_or("");
            let valid_transport = match kind {
                "stdio" => transport["command"]
                    .as_str()
                    .map(str::trim)
                    .is_some_and(|c| !c.is_empty()),
                "http" => transport["url"]
                    .as_str()
                    .map(str::trim)
                    .is_some_and(|u| u.starts_with("http://") || u.starts_with("https://")),
                _ => false,
            };
            if !valid_transport {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({
                        "error": "Provide a valid stdio command or http(s) URL.",
                        "code": "bad_request"
                    }),
                    false,
                );
            }
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if st
                .custom_mcp_servers
                .iter()
                .any(|s| s["id"].as_str() == Some(id.as_str()))
            {
                return write_json(
                    &mut stream,
                    "409 Conflict",
                    &json!({
                        "error": format!("A custom MCP server with id '{id}' already exists."),
                        "code": "conflict"
                    }),
                    false,
                );
            }
            let server = json!({
                "id": id,
                "name": name,
                "transport": transport,
                "enabled": false,
                "approved_command": false,
                "created_at": "2026-12-03T16:45:00Z",
                "notes": input["notes"].as_str().unwrap_or("")
            });
            st.custom_mcp_servers.push(server.clone());
            return write_json(&mut stream, "201 Created", &server, false);
        }
    }
    if let Some(rest) = path.strip_prefix("/api/local/mcp-servers/") {
        if let Some(raw_id) = rest.strip_suffix("/enabled") {
            if method == "PUT" && !raw_id.is_empty() && !raw_id.contains('/') {
                let id = percent_decode(raw_id);
                let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let Some(enabled) = input["enabled"].as_bool() else {
                    return write_json(
                        &mut stream,
                        "400 Bad Request",
                        &json!({
                            "error": "Provide a boolean 'enabled' field.",
                            "code": "bad_request"
                        }),
                        false,
                    );
                };
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(server) = st
                    .custom_mcp_servers
                    .iter_mut()
                    .find(|s| s["id"].as_str() == Some(id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({
                            "error": format!("No custom MCP server with id '{id}'."),
                            "code": "not_found"
                        }),
                        false,
                    );
                };
                server["enabled"] = json!(enabled);
                let updated = server.clone();
                return write_json(&mut stream, "200 OK", &updated, false);
            }
        } else if let Some(raw_id) = rest.strip_suffix("/validate") {
            if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                let id = percent_decode(raw_id);
                let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let approved = input["command_approved"].as_bool().unwrap_or(false);
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(server) = st
                    .custom_mcp_servers
                    .iter_mut()
                    .find(|s| s["id"].as_str() == Some(id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({
                            "error": format!("No custom MCP server with id '{id}'."),
                            "code": "not_found"
                        }),
                        false,
                    );
                };
                if !approved {
                    return write_json(
                        &mut stream,
                        "400 Bad Request",
                        &json!({
                            "error": "Command execution must be explicitly approved before sandbox validation.",
                            "code": "approval_required"
                        }),
                        false,
                    );
                }
                server["approved_command"] = json!(true);
                let server_name = server["name"].as_str().unwrap_or(&id).to_string();
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({
                        "ok": true,
                        "server_name": server_name,
                        "tools": [
                            {
                                "name": "list_files",
                                "description": "List files in the configured project folder"
                            },
                            {
                                "name": "read_file",
                                "description": "Read a file inside the configured project folder"
                            }
                        ],
                        "elapsed_ms": 42,
                        "warnings": []
                    }),
                    false,
                );
            }
        } else if method == "DELETE" && !rest.is_empty() && !rest.contains('/') {
            let id = percent_decode(rest);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = st.custom_mcp_servers.len();
            st.custom_mcp_servers
                .retain(|s| s["id"].as_str() != Some(id.as_str()));
            if st.custom_mcp_servers.len() == before {
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({
                        "error": format!("No custom MCP server with id '{id}'."),
                        "code": "not_found"
                    }),
                    false,
                );
            }
            return write_json(
                &mut stream,
                "200 OK",
                &json!({ "deleted": true, "id": id }),
                false,
            );
        }
    }

    // --- The one list and its search ---
    if path == "/api/local/other-evas" && is_get {
        return write_json(&mut stream, "200 OK", &one_list::answer(ctx, query), head_only);
    }
    if path == "/api/search" && method == "POST" {
        return write_json(&mut stream, "200 OK", &one_list::search(ctx, &req_body), false);
    }
    if path == "/api/references" && is_get {
        return write_json(&mut stream, "200 OK", &one_list::references(ctx, query), head_only);
    }

    // --- The Eva on another computer (/api/local/other-evas*) ---
    {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((status, body)) = other_evas::answer(method, path, &req_body, &mut st.other_eva_found) {
            drop(st);
            return write_json(&mut stream, status, &body, head_only);
        }
    }

    // --- Speech for the message box (/api/voice*) ---
    if path.starts_with("/api/voice") || path == "/api/preview/voice" {
        let mut takes = ctx.voice.lock().unwrap_or_else(|e| e.into_inner());
        let answer = voice::answer(&mut takes, method, path, query, &req_body);
        let slow = takes.is_slow(path);
        drop(takes);
        if slow {
            std::thread::sleep(Duration::from_secs(1));
        }
        match answer {
            Some((status, Value::Null)) => return write_response(&mut stream, status, "text/plain", b"", head_only),
            Some((status, body)) => return write_json(&mut stream, status, &body, head_only),
            None => {}
        }
    }

    // --- Open the Eva of another computer (/api/local/open-eva*) ---
    if let Ok(at) = stream.local_addr() {
        if let Some((status, body)) = open_eva::answer(method, path, &req_body, &at.to_string()) {
            return write_json(&mut stream, status, &body, head_only);
        }
    }

    // --- Connect, find, rename and remove a computer (/api/local/computers/*) ---
    if method == "POST" {
        if let Some(what) = path.strip_prefix("/api/local/computers/") {
            let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let (status, body) = computers::answer(what, &input, &mut st.machines);
            drop(st);
            return write_json(&mut stream, status, &body, head_only);
        }
    }

    // --- Save a computer (POST /api/local/machines) ---
    if method == "POST" && path == "/api/local/machines" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        let field = |key: &str| input[key].as_str().unwrap_or_default().trim().to_string();
        let (name, target) = (field("name"), field("target"));
        if name.is_empty() || target.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({"error": "Enter a name and SSH address.", "code": "bad_request"}),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.machines.push(json!({
            "name": name, "target": target, "require_pq_kex": false, "last_check": null
        }));
        return write_json(&mut stream, "201 Created", &json!({"added": true}), false);
    }

    // --- Local machine check (POST /api/local/machines/{name}/check) ---
    if method == "POST" {
        if let Some(rest) = path.strip_prefix("/api/local/machines/") {
            if let Some(raw_name) = rest.strip_suffix("/check") {
                if !raw_name.is_empty() && !raw_name.contains('/') {
                    let name = percent_decode(raw_name);
                    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.local_checks += 1;
                    let checked_at = format!("2026-12-03T16:40:{:02}Z", (st.local_checks % 60));
                    let Some(machine) = st
                        .machines
                        .iter_mut()
                        .find(|m| m["name"].as_str() == Some(name.as_str()))
                    else {
                        return write_json(
                            &mut stream,
                            "404 Not Found",
                            &json!({
                                "error": format!("No attached machine named '{name}'."),
                                "code": "not_found"
                            }),
                            false,
                        );
                    };
                    let require_pq = machine["require_pq_kex"].as_bool().unwrap_or(false);
                    let (kex_alg, pq_kex) = if require_pq {
                        ("mlkem768x25519-sha256", true)
                    } else {
                        ("curve25519-sha256", false)
                    };
                    machine["last_check"] = json!({
                        "checked_at": checked_at,
                        "reachable": true,
                        "kex_algorithm": kex_alg,
                        "pq_kex": pq_kex
                    });
                    let updated = machine.clone();
                    return write_json(
                        &mut stream,
                        "200 OK",
                        &json!({
                            "checked_at": checked_at,
                            "machine": updated
                        }),
                        false,
                    );
                }
            }
        }
    }

    // --- Local packs (POST /api/local/packs/... & DELETE /api/local/packs/{id}) ---
    if let Some(rest) = path.strip_prefix("/api/local/packs/") {
        if method == "POST" {
            if let Some(pack_id) = rest.strip_suffix("/setup") {
                if !pack_id.is_empty() && !pack_id.contains('/') {
                    let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                    let without_local_model = input["without_local_model"].as_bool().unwrap_or(false);
                    let download_own_model = input["download_own_model"].as_bool().unwrap_or(false);
                    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    if !st.pack_states.contains_key(pack_id) {
                        return write_json(
                            &mut stream,
                            "404 Not Found",
                            &json!({ "error": format!("Unknown pack '{pack_id}'.") }),
                            false,
                        );
                    }
                    if let Some(job) = &st.active_pack_job {
                        if matches!(job.state.as_str(), "waiting" | "running") {
                            return write_json(
                                &mut stream,
                                "409 Conflict",
                                &json!({ "error": "Another pack setup is already running." }),
                                false,
                            );
                        }
                    }
                    if pack_id == "heavy-vision" && !without_local_model {
                        return write_json(
                            &mut stream,
                            "400 Bad Request",
                            &json!({ "error": "No local model fits this computer for Vision studio. Choose setup without a local model to continue." }),
                            false,
                        );
                    }
                    let job_id = format!("pack-job-{}", st.next_pack_job_id);
                    st.next_pack_job_id += 1;
                    let (pack_name, total_bytes) =
                        preview_pack_meta(pack_id, without_local_model, download_own_model);
                    let job = PreviewPackJob {
                        job_id,
                        pack_id: pack_id.to_string(),
                        pack_name: pack_name.to_string(),
                        state: "running".to_string(),
                        cancel_requested: false,
                        download_own_model,
                        polls: 0,
                        overall_total_bytes: total_bytes,
                    };
                    let report = preview_pack_job_json(&job, "2026-12-03T16:40:01Z");
                    st.active_pack_job = Some(job);
                    return write_json(&mut stream, "202 Accepted", &report, false);
                }
            }
            if let Some(job_rest) = rest.strip_prefix("jobs/") {
                if let Some(job_id) = job_rest.strip_suffix("/stop") {
                    if !job_id.is_empty() && !job_id.contains('/') {
                        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                        let matches_job = st
                            .active_pack_job
                            .as_ref()
                            .is_some_and(|j| j.job_id == job_id);
                        if !matches_job {
                            return write_json(
                                &mut stream,
                                "404 Not Found",
                                &json!({ "error": format!("Setup job '{job_id}' was not found.") }),
                                false,
                            );
                        }
                        let (pack_id, report) = {
                            let job = st.active_pack_job.as_mut().unwrap();
                            job.cancel_requested = true;
                            job.state = "stopped".to_string();
                            let rep = preview_pack_job_json(job, "2026-12-03T16:40:05Z");
                            (job.pack_id.clone(), rep)
                        };
                        st.pack_states.insert(
                            pack_id,
                            json!({
                                "state": "partly_set_up",
                                "missing": ["Setup was stopped before finishing."]
                            }),
                        );
                        return write_json(&mut stream, "200 OK", &report, false);
                    }
                }
            }
        }
        if method == "DELETE" && !rest.is_empty() && !rest.contains('/') {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.pack_states.contains_key(rest) {
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": format!("Unknown pack '{rest}'.") }),
                    false,
                );
            }
            let was_installed = st.pack_states.get(rest).and_then(|v| v["state"].as_str()) != Some("not_set_up");
            st.pack_states.insert(rest.to_string(), json!({ "state": "not_set_up" }));
            return write_json(
                &mut stream,
                "200 OK",
                &json!({
                    "checked_at": "2026-12-03T16:40:10Z",
                    "pack_id": rest,
                    "was_installed": was_installed,
                    "removed_files": [format!("/home/user/.eva/packs/{rest}/AGENTS.md")],
                    "kept_shared_files": ["/home/user/.eva/models/qwen2.5-coder-7b-q4.gguf"]
                }),
                false,
            );
        }
    }

    // --- Custom routines (/api/routines/custom*) ---
    if path == "/api/routines/custom" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "checked_at": "2026-12-04T07:00:00Z",
                "timezone": "UTC",
                "limit": 50,
                "phone_chat": false,
                "routines": st.routines
            }),
            head_only,
        );
    }

    if path == "/api/routines/custom/draft" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let text = input["text"].as_str().unwrap_or("").trim();
        if text.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Tell Eva what to do and when.", "field": "text" }),
                false,
            );
        }
        let drafted = preview_draft_routine(text);
        return write_json(&mut stream, "200 OK", &drafted, false);
    }

    if path == "/api/routines/custom/capabilities" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let prompt = input["prompt"].as_str().unwrap_or("");
        let kind = input["schedule"]["kind"].as_str().unwrap_or("manual");
        let on = input["schedule"]["on"].as_str().unwrap_or("");
        let has_plugins = input["plugins"].as_array().is_some_and(|a| !a.is_empty());
        let has_sites = input["sites"].as_array().is_some_and(|a| !a.is_empty());
        let browser = input["browser"].as_str().unwrap_or("own");
        let caps = preview_routine_capabilities(prompt, kind, on, has_plugins, has_sites, browser);
        return write_json(&mut stream, "200 OK", &caps, false);
    }

    if path == "/api/routines/custom/when" && method == "POST" {
        let schedule: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        return write_json(&mut stream, "200 OK", &json!({ "schedule": schedule, "next": [] }), false);
    }

    if path == "/api/routines/custom" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        if let Err((msg, field)) = validate_routine_input(&input) {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": msg, "field": field }),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.routines.len() >= 50 {
            return write_json(
                &mut stream,
                "409 Conflict",
                &json!({ "error": "You already have 50 routines, which is the limit." }),
                false,
            );
        }
        let id = format!("rt-{}", st.next_routine_id);
        st.next_routine_id += 1;
        let routine = build_preview_routine(&id, &input, "2026-12-04T07:05:00Z", None);
        st.routines.insert(0, routine.clone());
        st.routine_runs.insert(id, Vec::new());
        return write_json(&mut stream, "201 Created", &routine, false);
    }

    if let Some(rest) = path.strip_prefix("/api/routines/custom/") {
        if let Some(raw_id) = rest.strip_suffix("/runs") {
            if is_get && !raw_id.is_empty() && !raw_id.contains('/') {
                let id = percent_decode(raw_id);
                let limit = query_param(query, "limit")
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(20)
                    .clamp(1, 50);
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let exists = st.routines.iter().any(|r| r["id"].as_str() == Some(id.as_str()));
                if !exists {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Routine not found." }),
                        head_only,
                    );
                }
                let runs: Vec<Value> = st
                    .routine_runs
                    .get(&id)
                    .map(|list| list.iter().take(limit).cloned().collect())
                    .unwrap_or_default();
                return write_json(&mut stream, "200 OK", &json!({ "runs": runs }), head_only);
            }
        } else if let Some(raw_id) = rest.strip_suffix("/run") {
            if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                let id = percent_decode(raw_id);
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(idx) = st.routines.iter().position(|r| r["id"].as_str() == Some(id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Routine not found." }),
                        false,
                    );
                };
                if st.routines[idx]["last_run"]["outcome"].as_str() == Some("running") {
                    return write_json(
                        &mut stream,
                        "409 Conflict",
                        &json!({ "error": "This routine is already running." }),
                        false,
                    );
                }
                let run_id = format!("run-rt-{}", st.next_routine_run_id);
                st.next_routine_run_id += 1;
                let run = json!({
                    "id": run_id,
                    "routine_id": id,
                    "started_at": "2026-12-04T07:10:00Z",
                    "outcome": "running",
                    "summary": "Working on this routine…",
                    "thread_id": "th-main",
                    "tools_used": [],
                    "refused": []
                });
                st.routines[idx]["last_run"] = run.clone();
                st.routine_runs.entry(id).or_default().insert(0, run.clone());
                return write_json(&mut stream, "202 Accepted", &json!({ "run": run }), false);
            }
        } else if let Some(raw_id) = rest.strip_suffix("/stop") {
            if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                let id = percent_decode(raw_id);
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(idx) = st.routines.iter().position(|r| r["id"].as_str() == Some(id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Routine not found." }),
                        false,
                    );
                };
                let mut stopped_run = st.routines[idx]["last_run"].clone();
                if stopped_run.is_object() {
                    stopped_run["outcome"] = json!("stopped");
                    stopped_run["finished_at"] = json!("2026-12-04T07:10:04Z");
                    stopped_run["summary"] = json!("Stopped before finishing.");
                    st.routines[idx]["last_run"] = stopped_run.clone();
                    if let Some(runs) = st.routine_runs.get_mut(&id) {
                        if let Some(first) = runs.first_mut() {
                            if first["id"] == stopped_run["id"] {
                                *first = stopped_run.clone();
                            }
                        }
                    }
                }
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": true, "run": stopped_run }),
                    false,
                );
            }
        } else if !rest.is_empty() && !rest.contains('/') {
            let id = percent_decode(rest);
            if method == "PUT" {
                let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                if let Err((msg, field)) = validate_routine_input(&input) {
                    return write_json(
                        &mut stream,
                        "400 Bad Request",
                        &json!({ "error": msg, "field": field }),
                        false,
                    );
                }
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(idx) = st.routines.iter().position(|r| r["id"].as_str() == Some(id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Routine not found." }),
                        false,
                    );
                };
                let created_at = st.routines[idx]["created_at"]
                    .as_str()
                    .unwrap_or("2026-12-04T07:05:00Z")
                    .to_string();
                let last_run = st.routines[idx].get("last_run").cloned();
                let mut input = input;
                if input["enabled"].is_null() {
                    input["enabled"] = st.routines[idx]["enabled"].clone();
                }
                let updated = build_preview_routine(&id, &input, &created_at, last_run);
                st.routines[idx] = updated.clone();
                return write_json(&mut stream, "200 OK", &updated, false);
            }
            if method == "DELETE" {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(idx) = st.routines.iter().position(|r| r["id"].as_str() == Some(id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Routine not found." }),
                        false,
                    );
                };
                st.routines.remove(idx);
                st.routine_runs.remove(&id);
                return write_json(&mut stream, "200 OK", &json!({ "ok": true }), false);
            }
        }
    }

    // --- Safe artifact file download/image route (GET /api/files/artifact?path=...) ---
    if path == "/api/files/artifact" && is_get {
        let req_path = query_param(query, "path").unwrap_or_default();
        let clean = req_path.trim();
        let lower = clean.to_ascii_lowercase();
        if clean.is_empty()
            || clean.contains('\0')
            || clean.split(['/', '\\']).any(|seg| seg == ".." || seg.starts_with('.'))
            || lower.ends_with("auth.json")
            || lower.ends_with(".env")
            || lower.ends_with(".pem")
            || lower.ends_with(".key")
        {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Invalid or disallowed artifact path." }),
                head_only,
            );
        }
        if lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".webp")
            || lower.ends_with(".gif")
        {
            return write_response(
                &mut stream,
                "200 OK",
                "image/png",
                PREVIEW_PNG_1X1,
                head_only,
            );
        }
        return write_response(
            &mut stream,
            "200 OK",
            "application/octet-stream",
            b"demo-artifact-content",
            head_only,
        );
    }

    // --- Chat engine & FreeHand settings (GET/PUT /api/settings/harness) ---
    if path == "/api/settings/harness" && is_get {
        let fh_fields = ctx.build.lock().unwrap_or_else(|e| e.into_inner()).freehand_settings_fields();
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let out = with_freehand_fields(preview_harness_settings_json(&st, ctx.scenario), fh_fields);
        return write_json(&mut stream, "200 OK", &out, head_only);
    }

    if path == "/api/settings/harness" && method == "PUT" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(eng) = input.get("chat_engine").and_then(Value::as_str) {
            let clean = eng.trim().to_ascii_lowercase();
            if !matches!(
                clean.as_str(),
                "harness" | "freehand" | "omp" | "pi" | "claude" | "codex" | "agy" | "classic"
            ) {
                return write_json(
                    &mut stream,
                    "422 Unprocessable Entity",
                    &json!({ "error": "Choose harness, freehand, omp, pi, claude, codex, agy, or classic.", "code": "invalid_chat_engine" }),
                    false,
                );
            }
            model_menu::start_with(&mut st, &clean);
            st.chat_engine = clean;
        }
        if let Some(mode) = input.get("chat_mode").and_then(Value::as_str) {
            let clean = mode.trim().to_ascii_lowercase();
            if !matches!(clean.as_str(), "chat" | "freeform" | "plan" | "build") {
                return write_json(
                    &mut stream,
                    "422 Unprocessable Entity",
                    &json!({ "error": "Choose chat, freeform, plan, or build.", "code": "invalid_chat_mode" }),
                    false,
                );
            }
            st.chat_mode = clean;
        }
        if let Some(fh) = input.get("freehand").and_then(Value::as_object) {
            if let Some(p) = fh.get("provider").and_then(Value::as_str) {
                if !p.trim().is_empty() {
                    st.freehand_provider = p.trim().to_string();
                }
            }
            if let Some(m) = fh.get("model") {
                st.freehand_model = m
                    .as_str()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
            if let Some(e) = fh.get("effort").and_then(Value::as_str) {
                if !e.trim().is_empty() {
                    st.freehand_effort = e.trim().to_string();
                }
            }
            if let Some(l) = fh.get("local_lane") {
                st.freehand_local_lane = l
                    .as_str()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
            }
            if let Some(th) = fh.get("enable_thinking").and_then(Value::as_bool) {
                st.freehand_enable_thinking = th;
            }
            if let Some(on) = fh.get("switch_on_limit").and_then(Value::as_bool) {
                st.freehand_switch_on_limit = on;
            }
        }
        let out = preview_harness_settings_json(&st, ctx.scenario);
        drop(st);
        let fh_fields = ctx.build.lock().unwrap_or_else(|e| e.into_inner()).freehand_settings_fields();
        return write_json(&mut stream, "200 OK", &with_freehand_fields(out, fh_fields), false);
    }

    if path == "/api/local/freehand/install-batteries" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.freehand_batteries_installed = true;
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "ok": true,
                "installed_files": [
                    "/home/user/.freehand/skills/eva-workspace/SKILL.md",
                    "/home/user/.freehand/skills/eva-plan-and-ask/SKILL.md",
                    "/home/user/.freehand/commands/plan.md",
                    "/home/user/.freehand/hooks/pre_bash.sh"
                ],
                "mcp_configured": true,
                "hooks_configured": true
            }),
            false,
        );
    }

    if path == "/api/local/harnesses/install-batteries" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let harness = parsed["harness"].as_str().unwrap_or("freehand").to_string();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if harness == "freehand" || harness == "all" {
            st.freehand_batteries_installed = true;
        }
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "ok": true,
                "harness": harness,
                "installed_files": [
                    "/home/user/.freehand/skills/eva-workspace/SKILL.md",
                    "/home/user/.freehand/skills/eva-memory-practices/SKILL.md"
                ],
                "mcp_configured": true,
                "hooks_configured": true
            }),
            false,
        );
    }

    if path == "/api/local/model-router" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let body = build_preview_model_router(&st, "2026-12-03T16:40:00Z", ctx.scenario);
        return write_json(&mut stream, "200 OK", &body, head_only);
    }

    if path == "/api/local/model-router/default" && (method == "PUT" || method == "POST") {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let kind = parsed["kind"].as_str().unwrap_or("").trim().to_string();
        let id = parsed["id"].as_str().unwrap_or("").trim().to_string();
        if id.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Choose a route id first.", "code": "bad_request" }),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        match kind.as_str() {
            "lane" => {
                if let Some(pos) = st.models.order.iter().position(|m| m == &id) {
                    let picked = st.models.order.remove(pos);
                    st.models.order.insert(0, picked);
                } else {
                    st.models.order.insert(0, id.clone());
                }
                st.models.off.retain(|m| m != &id);
                st.models.stored = true;
                st.models.changed_at = Some("2026-12-03T16:41:00Z".to_string());
                if parsed["clear_vendor_preferred"].as_bool().unwrap_or(true) {
                    st.model_router_preferred_vendor = None;
                    model_connections::clear_defaults(&mut st, None);
                }
                return write_json(&mut stream, "200 OK", &json!({ "ok": true, "kind": "lane", "id": id }), false);
            }
            "vendor_profile" => {
                st.model_router_preferred_vendor = Some(id.clone());
                model_connections::clear_defaults(&mut st, None);
                return write_json(&mut stream, "200 OK", &json!({ "ok": true, "kind": "vendor_profile", "id": id }), false);
            }
            "shared_provider" => {
                if !st.shared_providers.iter().any(|p| p["id"].as_str() == Some(id.as_str())) {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Shared provider not found.", "code": "not_found" }),
                        false,
                    );
                }
                model_connections::choose(&mut st, &id, true);
                return write_json(&mut stream, "200 OK", &json!({ "ok": true, "kind": "shared_provider", "id": id }), false);
            }
            other => {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({ "error": format!("Unsupported default route kind '{other}'."), "code": "bad_request" }),
                    false,
                );
            }
        }
    }

    if let Some(raw_id) = path.strip_prefix("/api/local/model-router/provider/") {
        if let Some(parent) = raw_id.strip_suffix("/models")
            .filter(|id| method == "POST" && !id.is_empty() && !id.contains('/'))
        {
            let input: Value = serde_json::from_slice(&req_body).unwrap_or(Value::Null);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let (status, body) = model_connections::add_model(&mut st, &percent_decode(parent), &input);
            return write_json(&mut stream, status, &body, false);
        }
        if method == "PATCH" && !raw_id.is_empty() && !raw_id.contains('/') {
            let input: Value = serde_json::from_slice(&req_body).unwrap_or(Value::Null);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let (status, body) = model_connections::update_model(&mut st, &percent_decode(raw_id), &input);
            return write_json(&mut stream, status, &body, false);
        }
        if method == "DELETE" && !raw_id.is_empty() && !raw_id.contains('/') {
            let id = percent_decode(raw_id);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if query_param(query, "models").as_deref() == Some("true") {
                st.shared_providers.retain(|p| p["account_id"] != id);
            }
            if st.shared_providers.iter().any(|p| p["account_id"] == id) {
                return write_json(
                    &mut stream,
                    "409 Conflict",
                    &json!({"code":"models_attached","error":"Remove this account’s saved models first."}),
                    false,
                );
            }
            let before = st.shared_providers.len();
            st.shared_providers.retain(|p| p["id"].as_str() != Some(id.as_str()));
            if st.shared_providers.len() == before {
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": "Shared provider not found.", "code": "not_found" }),
                    false,
                );
            }
            model_connections::clear_defaults(&mut st, Some(&id));
            return write_json(&mut stream, "200 OK", &json!({ "ok": true, "deleted": id }), false);
        }
    }


    if path == "/api/local/harness-defaults" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut machines = vec![json!({
            "id": "local",
            "label": "This computer",
            "kind": "local",
            "ready": true
        })];
        for m in &st.machines {
            machines.push(json!({
                "id": m["name"],
                "label": m["name"],
                "kind": "ssh",
                "ready": m["reachable"].as_bool().unwrap_or(false)
            }));
        }
        let fh = ctx.build.lock().unwrap_or_else(|e| e.into_inner()).freehand_settings_fields();
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "machines": machines,
                "harnesses": [
                    { "id": "freehand", "label": "FreeHand", "ready": true },
                    { "id": "codex", "label": "Codex", "ready": true },
                    { "id": "claude", "label": "Claude Code", "ready": true },
                    { "id": "omp", "label": "OMP", "ready": true },
                    { "id": "eva", "label": "Eva Native", "ready": true }
                ],
                "freehand": {
                    "provider": fh["provider"],
                    "model": fh["model"],
                    "effort": fh["effort"],
                    "batteries_installed": st.freehand_batteries_installed
                },
                "defaults": st.harness_defaults
            }),
            head_only,
        );
    }

    if path == "/api/local/harness-defaults" && (method == "PUT" || method == "POST") {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let machine = parsed["machine"].as_str().unwrap_or("local").trim();
        let harness = parsed["harness"].as_str().unwrap_or("").trim().to_string();
        if !matches!(machine, "" | "local") || !matches!(harness.as_str(), "eva" | "omp" | "pi" | "freehand") {
            return write_json(&mut stream, "400 Bad Request", &json!({ "error": "Choose a compatible agent on this computer." }), false);
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.harness_defaults.entry("local".into()).or_insert_with(|| json!({}))[&harness] = json!({
            "default_model": parsed["default_model"].as_str().unwrap_or("").trim(),
            "default_preset": parsed["default_preset"].as_str().unwrap_or("").trim(),
            "default_account_id": parsed["default_account_id"].as_str().unwrap_or("").trim(),
        });
        return write_json(&mut stream, "200 OK", &json!({ "ok": true, "defaults": st.harness_defaults }), false);
    }

    if path == "/api/local/servers/models" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        let address = input["address"].as_str().unwrap_or("").trim();
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let managed = format!("http://127.0.0.1:{}", st.engine_port);
        if st.engine_server_running && (address == managed || address == st.engine_port.to_string()) {
            return write_json(&mut stream, "200 OK", &json!({
                "base":format!("{managed}/v1"),"managed":true,
                "models":[{"id":st.engine_server_model,"context":st.engine_context}]
            }), false);
        }
        if matches!(address, "11434" | "http://127.0.0.1:11434" | "http://127.0.0.1:11434/v1" | "localhost:11434") {
            let example = local_servers_json("", ctx.scenario);
            if let Some(models) = example["endpoints"][0]["models"].as_array() {
                return write_json(&mut stream, "200 OK",
                    &json!({"base":"http://127.0.0.1:11434/v1","models":models}), false);
            }
        }
        return write_json(&mut stream, "409 Conflict", &json!({"error":"Choose a server from this preview."}), false);
    }

    if path == "/api/local/engine" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "info": {
                    "engine_ready": st.engine_ready,
                    "backend": "cuda"
                },
                "binary_found": st.engine_ready,
                "server": {
                    "running": st.engine_server_running,
                    "healthy": st.engine_server_running,
                    "pid": 42, "started_at": 1,
                    "model_id": st.engine_server_model,
                    "port": st.engine_port, "context":st.engine_context,
                    "address": if st.engine_server_running { Some(format!("http://127.0.0.1:{}", st.engine_port)) } else { None }
                }
            }),
            head_only,
        );
    }

    if path == "/api/local/engine/install" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.engine_job_seq += 1;
        st.engine_ready = true;
        let job_id = format!("engine-job-{}", st.engine_job_seq);
        let job = json!({
            "job_id": job_id,
            "status": "done",
            "percent": 100
        });
        return write_json(&mut stream, "202 Accepted", &json!({ "job_id": job_id, "job": job }), false);
    }

    if let Some(job_id) = path.strip_prefix("/api/local/engine/jobs/") {
        if is_get && !job_id.is_empty() && !job_id.contains('/') {
            return write_json(
                &mut stream,
                "200 OK",
                &json!({ "job": { "job_id": job_id, "status": "done", "percent": 100 } }),
                head_only,
            );
        }
    }

    if path == "/api/local/engine/start" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let model_id = parsed["model_id"].as_str().unwrap_or("").trim().to_string();
        if model_id.is_empty() {
            return write_json(&mut stream, "400 Bad Request", &json!({ "error": "Choose a model_id." }), false);
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.engine_ready = true;
        st.engine_server_running = true;
        st.engine_port = parsed["port"].as_u64().and_then(|n| u16::try_from(n).ok()).unwrap_or(10532);
        st.engine_context = parsed["context"].as_u64().unwrap_or(8192);
        st.engine_server_model = Some(model_id.clone());
        return write_json(&mut stream, "200 OK", &json!({ "ok": true, "running": true, "model_id": model_id }), false);
    }

    if path == "/api/local/engine/stop" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.engine_server_running = false;
        return write_json(&mut stream, "200 OK", &json!({ "ok": true, "running": false }), false);
    }

    if path == "/api/local/models/downloads" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        return write_json(&mut stream, "200 OK", &json!({ "jobs": st.model_downloads }), head_only);
    }

    if let Some(rest) = path.strip_prefix("/api/local/models/") {
        if let Some(id) = rest.strip_suffix("/download") {
            if method == "POST" && !id.is_empty() && !id.contains('/') {
                let model_id = percent_decode(id);
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.downloaded_local_models.insert(model_id.clone());
                st.model_downloads.insert(model_id.clone(), json!({"id":model_id, "phase":"done"}));
                return write_json(&mut stream, "200 OK", &json!({ "ok": true, "id": model_id, "phase": "done" }), false);
            }
        } else if let Some(id) = rest.strip_suffix("/cancel") {
            if method == "POST" && !id.is_empty() && !id.contains('/') {
                let model_id = percent_decode(id);
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.model_downloads.remove(&model_id);
                return write_json(&mut stream, "200 OK", &json!({ "ok": true, "id": model_id }), false);
            }
        } else if method == "DELETE" && !rest.is_empty() && !rest.contains('/') {
            let model_id = percent_decode(rest);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.downloaded_local_models.remove(&model_id);
            st.model_downloads.remove(&model_id);
            if st.engine_server_model.as_deref() == Some(model_id.as_str()) {
                st.engine_server_running = false;
                st.engine_server_model = None;
            }
            return write_json(&mut stream, "200 OK", &json!({ "ok": true, "deleted": model_id }), false);
        }
    }

    if path == "/api/preview/memory" && method == "POST" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.seed_memory();
        return write_json(&mut stream, "200 OK", &json!({"ok":true}), false);
    }
    if path == "/api/local/memory/paired-project" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        let (status, report) = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).paired_memory.review(input);
        return write_json(&mut stream, status, &report, false);
    }
    if let Some(rest) = path.strip_prefix("/api/local/memory/core") {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        let key = percent_decode(rest.trim_start_matches('/'));
        let (status, report) = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).core_notes.answer(method, &key, &input);
        return write_json(&mut stream, status, &report, head_only);
    }
    if path == "/api/local/memory/config" {
        if is_get {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            return write_json(&mut stream, "200 OK", &st.memory_config, head_only);
        }
        if method == "PUT" || method == "POST" {
            let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let global_on = parsed["global_memory_enabled"].as_bool().unwrap_or(false);
            let auto_on = parsed["auto_best_practices"].as_bool().unwrap_or(false);
            st.memory_config = json!({
                "global_memory_enabled": global_on,
                "folder_memory_default": parsed["folder_memory_default"].as_bool().unwrap_or(false),
                "auto_best_practices": auto_on,
                "carry_harness_settings": parsed["carry_harness_settings"].as_bool().unwrap_or(false)
            });
            for sc in &mut st.memory_scopes {
                if sc["id"].as_str() == Some("global") {
                    sc["enabled"] = json!(global_on);
                    sc["auto_practices"] = json!(auto_on);
                }
            }
            return write_json(&mut stream, "200 OK", &st.memory_config, false);
        }
    }

    if path == "/api/local/memory/scopes" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut scopes = st.memory_scopes.clone();
        for scope in &mut scopes {
            scope["entry_count"] = json!(st.memory_entries.iter().filter(|e| e["scope_id"] == scope["id"]).count());
        }
        return write_json(&mut stream, "200 OK", &json!({ "scopes":scopes,"config":st.memory_config }), head_only);
    }

    if path == "/api/local/memory/scopes/bind" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let folder = parsed["path"].as_str().or_else(|| parsed["folder"].as_str()).map(str::trim).filter(|s| !s.is_empty());
        let label = parsed["label"].as_str().map(str::trim).filter(|s| !s.is_empty());
        let enabled = parsed["enabled"].as_bool().unwrap_or(false);
        let auto_practices = parsed["auto_practices"].as_bool().unwrap_or(false);
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let (id, kind, path_val, label_val) = match folder {
            None => (
                "global".to_string(),
                "global".to_string(),
                Value::Null,
                label.unwrap_or("Global workspace memory").to_string(),
            ),
            Some(f) => {
                let sid = format!("folder:{}", f.trim_end_matches(&['/', '\\'][..]));
                let fname = f.rsplit(&['/', '\\'][..]).find(|s| !s.is_empty()).unwrap_or("folder");
                (sid, "folder".to_string(), json!(f), label.unwrap_or(fname).to_string())
            }
        };
        let scope_obj = json!({
            "id": id,
            "kind": kind,
            "path": path_val,
            "label": label_val,
            "enabled": enabled,
            "auto_practices": auto_practices,
            "entry_count": st.memory_entries.iter().filter(|e| e["scope_id"] == id).count()
        });
        st.memory_scopes.retain(|s| s["id"] != id);
        st.memory_scopes.push(scope_obj.clone());
        return write_json(&mut stream, "200 OK", &json!({ "scope": scope_obj }), false);
    }

    if let Some(raw) = path.strip_prefix("/api/local/memory/scopes/").and_then(|p| p.strip_suffix("/consolidation")) {
        let id = percent_decode(raw);
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.memory_scopes.iter().any(|s| s["id"] == id) {
            return write_json(&mut stream, "404 Not Found", &json!({"error":"Unknown memory location"}), false);
        }
        if method == "PUT" {
            let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
            if let Some(value) = input["enabled"].as_bool() {
                if value { st.grouped_scopes.insert(id.clone()); }
                else { st.grouped_scopes.remove(&id); }
            } else {
                return write_json(&mut stream, "400 Bad Request", &json!({"error":"Choose a grouping preference"}), false);
            }
        }
        return write_json(&mut stream, "200 OK", &st.memory_preview(&id), head_only);
    }
    if path == "/api/local/memory/entries" {
        if is_get {
            let scope_filter = query_param(query, "scope");
            let q_filter = query_param(query, "q").unwrap_or_default().to_lowercase();
            let separator = |c: char| !c.is_alphanumeric();
            let words: Vec<_> = q_filter.split(separator).filter(|w| !w.is_empty()).collect();
            let limit = query_param(query, "limit").and_then(|v| v.parse::<usize>().ok()).unwrap_or(20).clamp(1, 50);
            let offset = query_param(query, "offset").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut entries: Vec<Value> = st
                .memory_entries
                .iter()
                .filter(|e| {
                    if let Some(sc) = &scope_filter {
                        if !sc.is_empty() && e["scope_id"].as_str() != Some(sc.as_str()) {
                            return false;
                        }
                    }
                    if !words.is_empty() {
                        let hay = [e["title"].as_str(), e["body"].as_str()].into_iter().flatten()
                            .chain(e["tags"].as_array().into_iter().flatten().filter_map(Value::as_str))
                            .collect::<Vec<_>>().join(" ").to_lowercase();
                        if !words.iter().all(|word| hay.split(separator).any(|s| s == *word)) {
                            return false;
                        }
                    }
                    true
                })
                .skip(offset)
                .take(limit + 1)
                .cloned()
                .collect();
            let next = (entries.len() > limit).then(|| offset.saturating_add(limit));
            entries.truncate(limit);
            return write_json(&mut stream, "200 OK", &json!({ "entries": entries, "next_offset": next }), head_only);
        }
        if method == "POST" {
            let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
            let title = parsed["title"].as_str().unwrap_or("").trim().to_string();
            let body_txt = parsed["body"].as_str().unwrap_or("").trim().to_string();
            let kind = parsed["kind"].as_str().unwrap_or("decision").trim().to_string();
            let scope_id = parsed["scope_id"].as_str().unwrap_or("global").trim().to_string();
            let tags: Vec<_> = parsed["tags"].as_array().into_iter().flatten().filter_map(Value::as_str).take(12).collect();
            if title.is_empty() || body_txt.is_empty() {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "Title and body are required." }), false);
            }
            let combined = format!("{title}\n{body_txt}\n{}", tags.join(", "));
            if [
                ":L$$",
                "sk-",
                "ghp_",
                "github_pat_",
                "AIza",
                "ya29.",
                "hf_",
                "glpat-",
                "whsec_",
                "sk_live_",
                "rk_live_",
                "npm_",
                "AKIA",
                "ASIA",
                "BEGIN PRIVATE KEY",
            ]
            .iter()
            .any(|p| combined.contains(p))
            {
                return write_json(&mut stream, "400 Bad Request", &json!({ "error": "Refused to store memory: potential secret detected." }), false);
            }
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let id = format!("mem-preview-{}", st.next_memory_entry_id);
            st.next_memory_entry_id += 1;
            let entry = json!({
                "id": id,
                "scope_id": scope_id,
                "kind": kind,
                "title": title,
                "body": body_txt,
                "source": "user",
                "tags": tags,
                "helpful_count": 0,
                "unhelpful_count": 0,
                "updated_at": "2026-12-14T12:00:00Z"
            });
            let similar: Vec<_> = st.memory_entries.iter().filter(|e| {
                e["replaced_by"].is_null() && ["scope_id", "kind", "title"].iter().all(|key| e[key] == entry[key])
            }).take(3).cloned().collect();
            st.memory_entries.insert(0, entry.clone());
            return write_json(&mut stream, "201 Created", &json!({ "entry": entry, "similar": similar }), false);
        }
    }

    if let Some(rest) = path.strip_prefix("/api/local/memory/entries/") {
        if let Some(raw_id) = rest.strip_suffix("/rate") {
            if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                let id = percent_decode(raw_id);
                let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let helpful = parsed["helpful"].as_bool().unwrap_or(true);
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(entry) = st.memory_entries.iter_mut().find(|e| e["id"].as_str() == Some(id.as_str())) else {
                    return write_json(&mut stream, "404 Not Found", &json!({ "error": "Memory entry not found." }), false);
                };
                if helpful {
                    entry["helpful_count"] = json!(entry["helpful_count"].as_u64().unwrap_or(0) + 1);
                } else {
                    entry["unhelpful_count"] = json!(entry["unhelpful_count"].as_u64().unwrap_or(0) + 1);
                }
                let updated = entry.clone();
                return write_json(&mut stream, "200 OK", &json!({ "entry": updated }), false);
            }
        } else if (method == "PUT" && !rest.contains('/')) || (method == "POST" && rest.ends_with("/state")) {
            let id = percent_decode(rest.trim_end_matches("/state"));
            let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = st.memory_entries.iter_mut().find(|e| e["id"].as_str() == Some(id.as_str())) else {
                return write_json(&mut stream, "404 Not Found", &json!({ "error": "This note is no longer there. Reload the list." }), false);
            };
            if method == "POST" {
                entry["replaced_by"] = input["by"].clone();
            } else {
                for key in ["title", "body", "kind"] {
                    entry[key] = input[key].clone();
                }
            }
            let updated = entry.clone();
            return write_json(&mut stream, "200 OK", &json!({ "ok": true, "entry": updated }), false);
        } else if method == "DELETE" && !rest.is_empty() && !rest.contains('/') {
            let id = percent_decode(rest);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = st.memory_entries.len();
            st.memory_entries.retain(|e| e["id"].as_str() != Some(id.as_str()));
            if st.memory_entries.len() == before {
                return write_json(&mut stream, "404 Not Found", &json!({ "error": "Memory entry not found." }), false);
            }
            return write_json(&mut stream, "200 OK", &json!({ "ok": true, "deleted": id }), false);
        }
    }

    // --- Pasted secrets vault & config (/api/local/secrets*) ---
    if path == "/api/local/secrets/config" {
        if is_get {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = st.secrets_config.clone();
            out["vaulted_count"] = json!(st.secrets_vault.len());
            return write_json(&mut stream, "200 OK", &out, head_only);
        }
        if method == "PUT" {
            let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(m) = parsed["mode"].as_str() {
                if matches!(m, "auto" | "on" | "off") {
                    st.secrets_config["mode"] = json!(m);
                }
            }
            if let Some(r) = parsed["restore_in_tools"].as_bool() {
                st.secrets_config["restore_in_tools"] = json!(r);
            }
            let mut out = st.secrets_config.clone();
            out["vaulted_count"] = json!(st.secrets_vault.len());
            return write_json(&mut stream, "200 OK", &out, false);
        }
    }

    if path == "/api/local/secrets/obfuscate" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let input_text = parsed["text"].as_str().unwrap_or("");
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let mode = st.secrets_config["mode"].as_str().unwrap_or("auto");
        if mode == "off" {
            return write_json(
                &mut stream,
                "200 OK",
                &json!({ "text": input_text, "detections": [], "vaulted_count": st.secrets_vault.len() }),
                false,
            );
        }
        // The page found the value itself, so the whole text is one key.
        if let Some(kind) = parsed["whole"].as_str() {
            let placeholder = format!("$${kind}_{:08X}:L$$", st.secrets_vault.len() + 1);
            st.secrets_vault.insert(placeholder.clone(), input_text.to_string());
            return write_json(&mut stream, "200 OK", &json!({ "text": placeholder, "detections": [{ "placeholder": placeholder }] }), false);
        }
        let mut out_text = input_text.to_string();
        let mut detections = Vec::new();
        let rules = [
            ("AIza", "GOOGLE_KEY", "Google / Vertex API key"),
            ("ya29.", "GOOGLE_OAUTH", "Google OAuth token"),
            ("sk-", "OPENAI_KEY", "OpenAI / provider API key"),
            ("ghp_", "GITHUB_TOKEN", "GitHub personal access token"),
            ("github_pat_", "GITHUB_TOKEN", "GitHub personal access token"),
            ("hf_", "HF_TOKEN", "Hugging Face token"),
            ("glpat-", "GITLAB_TOKEN", "GitLab token"),
            ("AKIA", "AWS_KEY", "AWS access key"),
        ];
        for (prefix, kind, label) in rules {
            let mut search_from = 0usize;
            while let Some(rel) = out_text[search_from..].find(prefix) {
                let start = search_from + rel;
                let end = out_text[start..]
                    .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
                    .map(|e| start + e)
                    .unwrap_or(out_text.len());
                let token = out_text[start..end].to_string();
                if token.len() < prefix.len() + 6 {
                    search_from = end;
                    continue;
                }
                let seq = st.secrets_vault.len() + 1;
                let placeholder = st
                    .secrets_vault
                    .iter()
                    .find(|(_, v)| v.as_str() == token.as_str())
                    .map(|(k, _)| k.clone())
                    .unwrap_or_else(|| {
                        let ph = format!("$${kind}_{seq:08X}:L$$");
                        st.secrets_vault.insert(ph.clone(), token.clone());
                        ph
                    });
                out_text.replace_range(start..end, &placeholder);
                detections.push(json!({
                    "placeholder": placeholder,
                    "kind": kind,
                    "label": label,
                }));
                search_from = start + placeholder.len();
            }
        }
        return write_json(
            &mut stream,
            "200 OK",
            &json!({ "text": out_text, "detections": detections, "vaulted_count": st.secrets_vault.len() }),
            false,
        );
    }

    if path == "/api/local/secrets/vault" && method == "DELETE" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.secrets_vault.clear();
        return write_json(&mut stream, "200 OK", &json!({ "ok": true, "vaulted_count": 0 }), false);
    }

    // --- Structured multi-question batches (/api/questions*) ---
    if path == "/api/questions" && is_get {
        let dot_filter = query_param(query, "dot_id");
        let thread_filter = query_param(query, "thread_id");
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let batches: Vec<Value> = st
            .pending_questions
            .iter()
            .filter(|b| {
                if let Some(d) = &dot_filter {
                    if !d.is_empty() && b["dot_id"].as_str() != Some(d.as_str()) {
                        return false;
                    }
                }
                if let Some(t) = &thread_filter {
                    if b["thread_id"].as_str().unwrap_or_default() != t {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();
        return write_json(&mut stream, "200 OK", &json!({ "batches": batches }), head_only);
    }

    if let Some(rest) = path.strip_prefix("/api/questions/") {
        if let Some(raw_id) = rest.strip_suffix("/answer") {
            if method == "POST" && !raw_id.is_empty() && !raw_id.contains('/') {
                let batch_id = percent_decode(raw_id);
                let _input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(pos) = st
                    .pending_questions
                    .iter()
                    .position(|b| b["id"].as_str() == Some(batch_id.as_str()))
                else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Question batch not found." }),
                        false,
                    );
                };
                st.pending_questions.remove(pos);
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": true, "batch_id": batch_id }),
                    false,
                );
            }
        }
    }

    // --- Web Terminal presets & sessions (/api/local/terminal/*) ---
    if path == "/api/local/terminal/presets" && is_get {
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "enabled": true,
                "presets": [
                    { "id": "shell", "label": "Shell", "description": "Interactive login shell", "command_preview": "" },
                    { "id": "freehand-login-vertex", "label": "FreeHand Login (Google Vertex AI)", "description": "Attach Google Cloud ADC to FreeHand for Vertex AI", "command_preview": "freehand login vertex --default" },
                    { "id": "freehand-login-chatgpt", "label": "FreeHand Login (ChatGPT)", "description": "Sign in to FreeHand with ChatGPT", "command_preview": "freehand login --no-browser" },
                    { "id": "freehand-login-anthropic", "label": "FreeHand Login (Anthropic)", "description": "Configure FreeHand with an Anthropic API key", "command_preview": "freehand login anthropic" },
                    { "id": "freehand-status", "label": "FreeHand Status", "description": "Check FreeHand sign-in and provider status", "command_preview": "freehand status" },
                    { "id": "eva-plugins-list", "label": "Eva Plugins", "description": "List configured Eva plugins", "command_preview": "eva plugins list" },
                    { "id": "eva-doctor", "label": "Eva Doctor", "description": "Run Eva diagnostics", "command_preview": "eva doctor" }
                ]
            }),
            head_only,
        );
    }

    if path == "/api/local/terminal/sessions" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        return write_json(
            &mut stream,
            "200 OK",
            &json!({ "sessions": st.terminal_sessions }),
            head_only,
        );
    }

    if path == "/api/local/terminal/sessions" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let cols = input["cols"].as_u64().unwrap_or(100).clamp(40, 240) as u16;
        let rows = input["rows"].as_u64().unwrap_or(28).clamp(12, 80) as u16;
        let cwd = input["cwd"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("/home/user/demo-repo")
            .to_string();
        let preset = input["preset"].as_str().unwrap_or("shell").to_string();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let seq = st.next_terminal_session_seq;
        st.next_terminal_session_seq += 1;
        let session_id = format!("term-preview-{seq}");
        let ws_ticket = format!("preview-ticket-{seq:08x}");
        let summary = json!({
            "session_id": session_id,
            "shell": "/bin/bash",
            "command": preset,
            "cwd": cwd,
            "cols": cols,
            "rows": rows,
            "attached": false
        });
        st.terminal_sessions.push(summary);
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "session_id": session_id,
                "ws_ticket": ws_ticket,
                "shell": "/bin/bash",
                "cwd": cwd,
                "cols": cols,
                "rows": rows
            }),
            false,
        );
    }

    if let Some(raw_id) = path.strip_prefix("/api/local/terminal/sessions/") {
        if method == "DELETE" && !raw_id.is_empty() && !raw_id.contains('/') {
            let session_id = percent_decode(raw_id);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(pos) = st
                .terminal_sessions
                .iter()
                .position(|s| s["session_id"].as_str() == Some(session_id.as_str()))
            else {
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": "Terminal session not found." }),
                    false,
                );
            };
            st.terminal_sessions.remove(pos);
            return write_json(&mut stream, "200 OK", &json!({ "ok": true }), false);
        }
    }

    if path == "/api/local/plugins/desktop" && method == "POST" {
        let body: Value = serde_json::from_slice(&req_body).unwrap_or_default();
        return if body == json!({"action":"status"}) {
            write_json(&mut stream, "200 OK", &json!({"ok":true,"setup":{"platform":"preview"}}), false)
        } else {
            write_json(&mut stream, "403 Forbidden", &json!({"error":"The preview has no desktop access."}), false)
        };
    }

    // --- Plugin Accounts CRUD (/api/local/plugins/accounts*) ---
    if path == "/api/local/plugins/accounts" && method == "POST" {
        let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let service = input["service"].as_str().unwrap_or("").trim().to_ascii_lowercase();
        let label = input["label"].as_str().unwrap_or("").trim().to_string();
        if service.is_empty() || label.is_empty() || !plugin_example_input(&input, true) {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Choose a listed plugin and a short example name. No account details are accepted." }),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let seq = st.next_plugin_account_seq;
        st.next_plugin_account_seq += 1;
        let id = format!("a1b2c3d4e5f6{seq:04x}");
        let read_only = input["read_only"].as_bool().unwrap_or(true);
        let enabled_harnesses: Vec<String> = input
            .get("enabled_harnesses")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_else(|| vec!["eva".into()]);
        let slug_name = format!(
            "{service}-{}",
            label
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect::<String>()
        );
        let account = json!({
            "id": id,
            "service": service,
            "label": label,
            "name": slug_name,
            "ready": true,
            "needs_key": false,
            "key_state": "ready",
            "read_only": read_only,
            "fields": {},
            "enabled_harnesses": enabled_harnesses,
            "enabled_projects": []
        });
        st.plugin_accounts.push(account.clone());
        return write_json(
            &mut stream,
            "200 OK",
            &json!({ "ok": true, "account": preview_public_account_json(&account) }),
            false,
        );
    }

    if let Some(rest) = path.strip_prefix("/api/local/plugins/accounts/") {
        if let Some(raw_acc) = rest.strip_suffix("/test") {
            if method == "POST" && !raw_acc.is_empty() && !raw_acc.contains('/') {
                let query_id = percent_decode(raw_acc);
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(acc) = find_preview_plugin_account(&st.plugin_accounts, &query_id) else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Plugin account not found." }),
                        false,
                    );
                };
                let ready = acc["ready"].as_bool().unwrap_or(false);
                let label = acc["label"].as_str().unwrap_or("Plugin");
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({
                        "ok": ready,
                        "ready": ready,
                        "detail": if ready {
                            format!("{label} is ready in this preview.")
                        } else {
                            format!("{label} is an offline example.")
                        },
                        "tools_count": if ready && acc["service"] == "github" { 3 } else { 0 }
                    }),
                    false,
                );
            }
        } else if !rest.is_empty() && !rest.contains('/') {
            let query_id = percent_decode(rest);
            if method == "PUT" {
                let input: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                if !plugin_example_input(&input, false) {
                    return write_json(&mut stream, "400 Bad Request",
                        &json!({"error":"Only example permissions are accepted."}), false);
                }
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(pos) = find_preview_plugin_account_idx(&st.plugin_accounts, &query_id) else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Plugin account not found." }),
                        false,
                    );
                };
                let acc = &mut st.plugin_accounts[pos];
                if let Some(ro) = input.get("read_only").and_then(Value::as_bool) {
                    acc["read_only"] = json!(ro);
                }
                if let Some(harnesses) = input.get("enabled_harnesses").and_then(Value::as_array) {
                    acc["enabled_harnesses"] = Value::Array(harnesses.clone());
                }
                if let Some(projects) = input.get("enabled_projects").and_then(Value::as_array) {
                    acc["enabled_projects"] = Value::Array(projects.clone());
                }
                let out = preview_public_account_json(acc);
                return write_json(&mut stream, "200 OK", &json!({ "ok": true, "account": out }), false);
            }
            if method == "DELETE" {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(pos) = find_preview_plugin_account_idx(&st.plugin_accounts, &query_id) else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Plugin account not found." }),
                        false,
                    );
                };
                st.plugin_accounts.remove(pos);
                return write_json(&mut stream, "200 OK", &json!({ "ok": true }), false);
            }
        }
    }

    // --- One connected app (/api/local/plugins/{account}/...) ---
    if let Some(rest) = path.strip_prefix("/api/local/plugins/") {
        if let Some(id) = rest.strip_suffix("/project").filter(|_| method == "POST") {
            let input: Value = serde_json::from_slice(&req_body).unwrap_or_default();
            let Some(on) = input["enabled"].as_bool() else {
                return write_json(&mut stream, "400 Bad Request", &json!({"error":"Choose a project."}), false);
            };
            let folder = {
                let pp = ctx.projects.lock().unwrap_or_else(|e| e.into_inner());
                let Some(project) = pp.find(input["project_id"].as_str().unwrap_or("")) else {
                    return write_json(&mut stream, "404 Not Found", &json!({"error":"Unknown preview project."}), false);
                };
                if on && project.sandbox_enabled {
                    return write_json(&mut stream, "409 Conflict", &json!({"error":"Use an available project without a sandbox."}), false);
                }
                Value::String(project.folder.clone())
            };
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let Some(acc) = st.plugin_accounts.iter_mut().find(|a| a["id"] == id) else {
                return write_json(&mut stream, "404 Not Found", &json!({"error":"Unknown preview account."}), false);
            };
            let mut current = acc["enabled_projects"].as_array().cloned().unwrap_or_default();
            if current.contains(&folder) == on {
                return write_json(&mut stream, "409 Conflict", &json!({"error":"Project access changed."}), false);
            }
            if (on && !current.is_empty()) || (!on && current.len() == 1) {
                acc["programs"] = json!({});
            }
            if on { current.push(folder); } else { current.retain(|p| p != &folder); }
            acc["enabled_projects"] = Value::Array(current);
            return write_json(&mut stream, "200 OK", &json!({"ok":true,"account":preview_public_account_json(acc)}), false);
        }

        if let Some((raw_account, part)) = rest.split_once('/') {
            let query = percent_decode(raw_account);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pos) = find_preview_plugin_account_idx(&st.plugin_accounts, &query) {
                let acc = &mut st.plugin_accounts[pos];
                let answer = match (is_get, part) {
                    (true, "tools") => Some(("200 OK", apps::report(acc))),
                    (true, "who") => Some(("200 OK", json!({"agents": [{"id": "eva", "name": "Eva", "can_use": true}], "only_for": acc["only_for"]}))),
                    _ if method == "POST" => apps::act(acc, part, &serde_json::from_slice(&req_body).unwrap_or_default()),
                    _ => None,
                };
                if let Some((status, body)) = answer {
                    return write_json(&mut stream, status, &body, head_only);
                }
            }
        }
    }

    // --- Look at a folder (GET /api/local/look?folder=...) ---
    if path == "/api/local/look" && is_get {
        let folder = query_param(query, "folder")
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        if folder.is_empty()
            || folder.contains("does-not-exist")
            || folder.contains("nonexistent")
            || folder.contains("missing")
        {
            return write_json(
                &mut stream,
                "404 Not Found",
                &json!({ "error": "Folder does not exist on this computer." }),
                head_only,
            );
        }
        return write_json(
            &mut stream,
            "200 OK",
            &local_look_json(&folder),
            head_only,
        );
    }

    // The preview can only list, inspect and render prompts.
    if path == "/api/local/templates" || path.starts_with("/api/local/templates/") {
        let (status, data) = templates::response(ctx, method, path, query, &req_body);
        return write_json(&mut stream, status, &data, head_only);
    }

    // --- Makers (/api/local/makers...) ---
    if path == "/api/local/makers" && is_get {
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "makers": [
                    {
                        "id": "skill",
                        "title": "New skill",
                        "level": "Guarded",
                        "description": "Stage a reusable skill folder and validate its structure and safety checks before turning it on."
                    },
                    {
                        "id": "mcp",
                        "title": "New tool server",
                        "level": "Guarded",
                        "description": "Generate a local MCP server, test its tools in a scrubbed sandbox, and keep it disabled until reviewed."
                    }
                ],
                "validation_rules": [
                    "New items stay disabled until reviewed",
                    "Secret scan runs before staging",
                    "MCP sandbox check requires explicit approval"
                ]
            }),
            head_only,
        );
    }

    if path == "/api/local/makers/skill" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let name = parsed["name"].as_str().unwrap_or("").trim().to_string();
        let description = parsed["description"].as_str().unwrap_or("").trim().to_string();
        let instructions = parsed["instructions"].as_str().unwrap_or("").trim().to_string();
        let valid_slug = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !valid_slug {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Use a lowercase name with letters, numbers, dashes, or underscores (for example: release-notes).",
                    "code": "invalid_name",
                    "validation": {
                        "valid": false,
                        "errors": ["Skill name must be a lowercase slug."],
                        "warnings": []
                    }
                }),
                false,
            );
        }
        if description.is_empty() || instructions.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Provide a description and instructions for the skill.",
                    "code": "bad_request",
                    "validation": {
                        "valid": false,
                        "errors": ["Description and instructions are required."],
                        "warnings": []
                    }
                }),
                false,
            );
        }
        let combined = format!("{description}\n{instructions}");
        if combined.contains("BEGIN PRIVATE KEY")
            || combined.contains("sk-live-")
            || combined.contains("ghp_")
        {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Possible secret detected in skill text. Remove credentials before staging.",
                    "code": "secret_detected",
                    "validation": {
                        "valid": false,
                        "errors": ["Secret-like token found in skill instructions."],
                        "warnings": []
                    }
                }),
                false,
            );
        }
        return write_json(
            &mut stream,
            "201 Created",
            &json!({
                "name": name,
                "description": description,
                "dir": format!("/home/user/.eva/skills-staged/{name}"),
                "enabled": false,
                "notice": "Not enabled yet — review before turning on",
                "validation": {
                    "valid": true,
                    "errors": [],
                    "warnings": []
                }
            }),
            false,
        );
    }

    if path == "/api/local/makers/mcp" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let id = parsed["id"].as_str().unwrap_or("").trim().to_string();
        let name = parsed["name"].as_str().unwrap_or("").trim().to_string();
        let tool_name = parsed["tool_name"].as_str().unwrap_or("").trim().to_string();
        let tool_description = parsed["tool_description"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        let validate = parsed["validate"].as_bool().unwrap_or(true);
        let command_approved = parsed["command_approved"].as_bool().unwrap_or(false);

        let valid_id = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
            && id
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !valid_id || name.is_empty() || tool_name.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Provide a lowercase server ID, name, and tool name.",
                    "code": "bad_request"
                }),
                false,
            );
        }
        if validate && !command_approved {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({
                    "error": "Approve running the generated server in a scrubbed sandbox to test its tools.",
                    "code": "approval_required"
                }),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st
            .custom_mcp_servers
            .iter()
            .any(|s| s["id"].as_str() == Some(id.as_str()))
        {
            return write_json(
                &mut stream,
                "409 Conflict",
                &json!({
                    "error": format!("A custom MCP server with id '{id}' already exists."),
                    "code": "conflict"
                }),
                false,
            );
        }
        let server = json!({
            "id": id,
            "name": name,
            "transport": {
                "kind": "stdio",
                "command": format!("/home/user/.eva/mcp-generated/{id}/server"),
                "args": []
            },
            "enabled": false,
            "approved_command": command_approved,
            "created_at": "2026-12-04T18:58:00Z",
            "notes": format!("Made with Eva (tool: {tool_name})")
        });
        st.custom_mcp_servers.push(server.clone());
        let desc = if tool_description.is_empty() {
            format!("Run {tool_name}")
        } else {
            tool_description
        };
        return write_json(
            &mut stream,
            "201 Created",
            &json!({
                "server": server,
                "enabled": false,
                "notice": "Not enabled yet — review before turning on",
                "validation": {
                    "ok": true,
                    "sandboxed": validate,
                    "tools": [
                        {
                            "name": tool_name,
                            "description": desc
                        }
                    ]
                }
            }),
            false,
        );
    }

    // --- Code factories (/api/local/factories...) ---
    if path == "/api/local/factories" && is_get {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let machine_param = query_param(query, "machine")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let machines: Vec<String> = st
            .machines
            .iter()
            .filter_map(|m| m["name"].as_str().map(str::to_string))
            .collect();
        let factories: Vec<Value> = st
            .factories
            .iter()
            .filter(|f| match machine_param.as_deref() {
                None | Some("all") => true,
                Some("local") => f.get("machine").and_then(Value::as_str).is_none(),
                Some(target) => f
                    .get("machine")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.eq_ignore_ascii_case(target)),
            })
            .map(|f| {
                let mut item = f.clone();
                add_effective_level(&mut item, &st.work_level);
                if item.get("machine").is_none() {
                    item["batch_preview"] = json!(true);
                }
                item
            })
            .collect();
        let selected = machine_param.as_deref().unwrap_or("all");
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "factories": factories,
                "machine": selected,
                "machines": machines,
                "warnings": []
            }),
            head_only,
        );
    }

    if path == "/api/local/factories/plan" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let folder = parsed["folder"].as_str().unwrap_or("").trim().to_string();
        if folder.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Folder is required to plan a factory." }),
                false,
            );
        }
        let purpose = parsed["purpose"].as_str().unwrap_or("").trim().to_string();
        let planner_model = parsed["planner_model"].as_str().unwrap_or("").trim().to_string();
        let seg = folder
            .trim_end_matches(&['/', '\\'][..])
            .rsplit(&['/', '\\'][..])
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("my-factory");
        let suggested_name: String = seg
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '-' })
            .collect();
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "folder": folder,
                "purpose": purpose,
                "planner_model": planner_model,
                "suggested_name": suggested_name,
                "planning_method": "folder_inspection",
                "model_called": false,
                "suggested_checks": ["cargo test"],
                "check_evidence": ["Cargo.toml"],
                "optional_checks": [],
                "suggested_rules_file": "AGENTS.md",
                "suggested_level": "guarded",
                "suggested_worker": "auto",
                "suggested_protected_paths": ["tests/**", "Cargo.lock"],
                "context_summary": "18 files · Rust · cargo · AGENTS.md · Branch main",
                "rationale": ["Runs the standard verification commands for cargo."]
            }),
            false,
        );
    }

    if path == "/api/local/factories/prepare" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let folder = parsed["folder"].as_str().unwrap_or("").trim().to_string();
        let name = parsed["name"].as_str().unwrap_or("").trim().to_string();
        if folder.is_empty() || name.is_empty() {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Folder and factory name are required." }),
                false,
            );
        }
        let checks: Vec<String> = parsed["checks"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_else(|| vec!["cargo test".to_string()]);
        let worker = parsed["worker"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto")
            .to_string();
        let level = parsed["level"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("guarded")
            .to_lowercase();
        let rules_file = parsed["rules_file"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let purpose = parsed["purpose"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let planner_model = parsed["planner_model"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(refusal) = above_work_level_refusal(&level, &st.work_level) {
                drop(st);
                return write_json(&mut stream, "409 Conflict", &refusal, false);
            }
        }
        let autonomous = level == "autonomous";
        let limits = if autonomous {
            let [minutes, concurrent, daily] = ["minutes_per_run", "runs_at_once", "runs_per_day"]
                .map(|field| parsed["limits"][field].as_u64().unwrap_or(0));
            if [minutes, concurrent, daily].iter().any(|&v| v == 0 || v > u64::from(u32::MAX)) {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({ "error": "Autonomous factories require three positive run limits." }),
                    false,
                );
            }
            json!({ "minutes_per_run": minutes, "runs_at_once": concurrent, "runs_per_day": daily })
        } else {
            json!({})
        };
        let recipe = json!({
            "version": 1,
            "name": name,
            "folder": folder,
            "checks": checks,
            "worker": worker,
            "rules_file": rules_file,
            "purpose": purpose,
            "planner_model": planner_model,
            "level": level,
            "repair_passes": if autonomous { 3 } else { 1 },
            "deliver": { "mode": "branch", "merge_to_main": false },
            "limits": limits,
            "plugins": [],
            "kits": [],
            "stages": { "critic": false, "reviewers": false, "negative_test": false },
            "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"]
        });
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let confirm_id = format!("confirm-preview-{}", st.next_factory_confirm_id);
        st.next_factory_confirm_id += 1;
        st.pending_factory_confirms
            .insert(confirm_id.clone(), recipe.clone());
        return write_json(
            &mut stream,
            "200 OK",
            &json!({
                "confirm_id": confirm_id,
                "expires_in_secs": 300,
                "folder": folder,
                "recipe": recipe,
                "checks_to_run": checks,
                "keep_in_folder": false,
                "trust_required": true,
                "autonomous": autonomous
            }),
            false,
        );
    }

    if path == "/api/local/factories/confirm" && method == "POST" {
        let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
        let confirm_id = parsed["confirm_id"].as_str().unwrap_or("").trim().to_string();
        let trust = parsed["trust"].as_bool().unwrap_or(false);
        if !trust {
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Folder trust is required before running checks.", "code": "trust_required" }),
                false,
            );
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(recipe) = st.pending_factory_confirms.get(&confirm_id).cloned() else {
            return write_json(
                &mut stream,
                "404 Not Found",
                &json!({ "error": "Confirmation id was not found or already used.", "code": "confirm_not_found" }),
                false,
            );
        };
        let level = recipe["level"].as_str().unwrap_or("guarded").to_string();
        if let Some(refusal) = above_work_level_refusal(&level, &st.work_level) {
            st.pending_factory_confirms.remove(&confirm_id);
            return write_json(&mut stream, "409 Conflict", &refusal, false);
        }
        if level == "autonomous" && parsed["confirm"].as_str() != recipe["name"].as_str() {
            let code = if parsed["confirm"].is_string() {
                "autonomous_confirm_failed"
            } else {
                "autonomous_confirm_required"
            };
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": "Type the factory name exactly to confirm Autonomous.", "code": code }),
                false,
            );
        }
        st.pending_factory_confirms.remove(&confirm_id);
        let checks: Vec<String> = recipe["checks"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        if let Some(bad) = checks.iter().find(|c| c.contains("fail-check") || c.trim() == "false") {
            return write_json(
                &mut stream,
                "422 Unprocessable Entity",
                &json!({
                    "error": format!("Baseline check failed: {bad}"),
                    "code": "checks_failed",
                    "failed_command": bad,
                    "output_tail": "test result: FAILED. 0 passed; 1 failed"
                }),
                false,
            );
        }
        let name = recipe["name"].as_str().unwrap_or("demo-app").to_string();
        let autonomous = level == "autonomous";
        let summary = json!({
            "name": name,
            "folder": recipe["folder"],
            "level": level,
            "autonomous": autonomous,
            "worker": recipe["worker"],
            "rules_file": recipe["rules_file"],
            "purpose": recipe["purpose"],
            "planner_model": recipe["planner_model"],
            "checks": recipe["checks"],
            "checks_proven": true,
            "deliver": recipe["deliver"],
            "limits": recipe["limits"]
        });
        st.factories.retain(|f| f["name"].as_str() != Some(name.as_str()));
        st.factories.push(summary);
        st.factory_revision += 1;
        return write_json(
            &mut stream,
            "201 Created",
            &json!({
                "recipe": recipe,
                "state": { "checks_proven": true, "keep_in_folder": false },
                "autonomous": autonomous
            }),
            false,
        );
    }

    if let Some(rest) = path.strip_prefix("/api/local/factories/") {
        if let Some(raw_name) = rest.strip_suffix("/graph") {
            if is_get && !raw_name.is_empty() && !raw_name.contains('/') {
                let name = percent_decode(raw_name);
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(factory) = st.factories.iter().find(|f| f["name"].as_str() == Some(name.as_str())) {
                    let mut graph = local_factory_graph_json(factory);
                    add_effective_level(&mut graph, &st.work_level);
                    return write_json(&mut stream, "200 OK", &graph, head_only);
                }
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": format!("Code factory '{name}' was not found.") }),
                    head_only,
                );
            }
        } else if let Some(raw_name) = rest.strip_suffix("/level") {
            if (method == "PUT" || method == "POST") && !raw_name.is_empty() && !raw_name.contains('/') {
                let name = percent_decode(raw_name);
                let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let level = parsed["level"].as_str().unwrap_or("guarded").trim().to_lowercase();
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(refusal) = above_work_level_refusal(&level, &st.work_level) {
                    drop(st);
                    return write_json(&mut stream, "409 Conflict", &refusal, false);
                }
                let work_level = st.work_level.clone();
                let Some(factory) = st.factories.iter_mut().find(|f| f["name"].as_str() == Some(name.as_str())) else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": format!("Code factory '{name}' was not found.") }),
                        false,
                    );
                };
                if level == "autonomous" {
                    let confirm = parsed["confirm"].as_str().unwrap_or("").trim();
                    let minutes = parsed["minutes_per_run"].as_u64().unwrap_or(0);
                    let at_once = parsed["runs_at_once"].as_u64().unwrap_or(0);
                    let per_day = parsed["runs_per_day"].as_u64().unwrap_or(0);
                    if confirm != name {
                        return write_json(
                            &mut stream,
                            "400 Bad Request",
                            &json!({ "error": "Repeat the factory name to confirm Autonomous mode." }),
                            false,
                        );
                    }
                    if minutes == 0 || at_once == 0 || per_day == 0 {
                        return write_json(
                            &mut stream,
                            "400 Bad Request",
                            &json!({ "error": "Autonomous mode requires minutes_per_run, runs_at_once, and runs_per_day." }),
                            false,
                        );
                    }
                    factory["limits"] = json!({
                        "minutes_per_run": minutes,
                        "runs_at_once": at_once,
                        "runs_per_day": per_day
                    });
                }
                let autonomous = level == "autonomous";
                factory["level"] = json!(level);
                factory["autonomous"] = json!(autonomous);
                let mut resp = json!({
                    "name": name,
                    "level": factory["level"],
                    "autonomous": autonomous,
                    "autonomous_mark": if autonomous { Some("[AUTONOMOUS]") } else { None },
                    "limits": factory["limits"],
                    "deliver": factory["deliver"],
                    "repair_passes": if autonomous { 3 } else { 1 }
                });
                st.factory_revision += 1;
                add_effective_level(&mut resp, &work_level);
                return write_json(&mut stream, "200 OK", &resp, false);
            }
        } else if let Some(raw_name) = rest.strip_suffix("/run") {
            if method == "POST" && !raw_name.is_empty() && !raw_name.contains('/') {
                let name = percent_decode(raw_name);
                let parsed: Value = serde_json::from_slice(&req_body).unwrap_or_else(|_| json!({}));
                let task = parsed["task"].as_str().unwrap_or("").trim().to_string();
                let dry_run = parsed["dry_run"].as_bool().unwrap_or(false);
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(factory) = st.factories.iter().find(|f| f["name"].as_str() == Some(name.as_str())) else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": format!("Code factory '{name}' was not found.") }),
                        false,
                    );
                };
                if let Some(expected) = parsed.get("expected_recipe_revision") {
                    if expected != &json!(format!("{:064x}", st.factory_revision)) {
                        return write_json(
                            &mut stream,
                            "409 Conflict",
                            &json!({ "code": "recipe_changed", "error": "Review the changed factory before starting." }),
                            false,
                        );
                    }
                }
                let folder = factory["folder"].as_str().unwrap_or("/home/user/demo-repo");
                let worker = factory["worker"].as_str().unwrap_or("auto");
                let level = factory["level"].as_str().unwrap_or("guarded");
                let autonomous = factory["autonomous"].as_bool().unwrap_or(false);
                let cmd_line = format!(
                    "wb run '{task}' --repo {folder} --workflow sdlc --profile {worker}"
                );
                let mut resp = json!({
                    "name": name,
                    "level": level,
                    "autonomous": autonomous,
                    "dry_run": dry_run,
                    "program": "wb",
                    "args": ["run", task, "--repo", folder, "--workflow", "sdlc", "--profile", worker],
                    "command_line": cmd_line,
                    "notices": []
                });
                if !dry_run {
                    resp["exit_code"] = json!(0);
                    resp["stdout"] = json!("Run finished cleanly.");
                    resp["stderr"] = json!("");
                }
                return write_json(&mut stream, "200 OK", &resp, false);
            }
        } else if !rest.is_empty() && !rest.contains('/') {
            let name = percent_decode(rest);
            if is_get {
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(factory) = st.factories.iter().find(|f| f["name"].as_str() == Some(name.as_str())) {
                    let mut detail = json!({
                            "recipe_revision": format!("{:064x}", st.factory_revision),
                            "active_runs": [],
                            "recipe": {
                                "version": 1,
                                "name": factory["name"],
                                "folder": factory["folder"],
                                "checks": factory["checks"],
                                "worker": factory["worker"],
                                "rules_file": factory["rules_file"],
                                "level": factory["level"],
                                "repair_passes": 1,
                                "deliver": factory["deliver"],
                                "limits": factory["limits"],
                                "plugins": [],
                                "kits": [],
                                "stages": { "critic": false, "reviewers": false, "negative_test": false },
                                "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"]
                            },
                            "state": {
                                "checks_proven": factory["checks_proven"],
                                "keep_in_folder": false
                            },
                            "autonomous": factory["autonomous"],
                            "level": factory["level"]
                        });
                    add_effective_level(&mut detail, &st.work_level);
                    return write_json(&mut stream, "200 OK", &detail, head_only);
                }
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": format!("Code factory '{name}' was not found.") }),
                    head_only,
                );
            }
            if method == "DELETE" {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let before = st.factories.len();
                st.factories.retain(|f| f["name"].as_str() != Some(name.as_str()));
                if st.factories.len() == before {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": format!("Code factory '{name}' was not found.") }),
                        false,
                    );
                }
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "removed": true, "name": name }),
                    false,
                );
            }
        }
    }

    // --- Local machine & models (/api/local/*) ---
    if path.starts_with("/api/local/") && is_get {
        let fresh = matches!(
            query_param(query, "fresh")
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("1" | "true" | "yes")
        );
        let checked_at = {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if fresh {
                st.local_checks += 1;
            }
            format!("2026-12-03T16:40:{:02}Z", (st.local_checks % 60))
        };

        match path {
            "/api/local/hardware" => {
                return write_json(&mut stream, "200 OK", &local_hardware_json(&checked_at), head_only);
            }
            "/api/local/doctor" => {
                return write_json(&mut stream, "200 OK", &local_doctor_json(&checked_at, ctx.scenario), head_only);
            }
            "/api/local/sign-ins" => {
                return write_json(&mut stream, "200 OK", &local_sign_ins_json(), head_only);
            }
            "/api/local/servers" => {
                return write_json(&mut stream, "200 OK", &local_servers_json(&checked_at, ctx.scenario), head_only);
            }
            "/api/local/recommendation" => {
                return write_json(
                    &mut stream,
                    "200 OK",
                    &local_recommendation_json(&checked_at),
                    head_only,
                );
            }
            "/api/local/models" => {
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let mut body = local_models_json(&checked_at);
                if let Some(arr) = body["models"].as_array_mut() {
                    for m in arr {
                        if let Some(id) = m["id"].as_str() {
                            if st.downloaded_local_models.contains(id) {
                                m["installed"] = json!(true);
                            }
                        }
                    }
                }
                return write_json(&mut stream, "200 OK", &body, head_only);
            }
            "/api/local/machines" => {
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                return write_json(
                    &mut stream,
                    "200 OK",
                    &json!({
                        "checked_at": checked_at,
                        "add_command": "eva machines add <name> <user@host>",
                        "machines": st.machines
                    }),
                    head_only,
                );
            }
            "/api/local/plugins/native-sources" => {
                let kits = local_kits_json(&checked_at);
                let mut skills = preview_starter_skills();
                if let Some(bundled) = kits["kits"][0]["skills"].as_array() {
                    skills.extend(bundled.iter().cloned());
                }
                return write_json(&mut stream, "200 OK", &json!({
                    "servers": [], "skills": skills
                }), head_only);
            }
            "/api/local/plugins" => {
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                return write_json(
                    &mut stream,
                    "200 OK",
                    &local_plugins_json(&checked_at, &st.plugin_accounts),
                    head_only,
                );
            }
            "/api/local/kits" => {
                return write_json(&mut stream, "200 OK", &local_kits_json(&checked_at), head_only);
            }
            "/api/local/lanes" => {
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let mut lanes = local_lanes_json(&checked_at, ctx.scenario);
                follow_model_order(&mut lanes, ctx.scenario, &st.models);
                return write_json(&mut stream, "200 OK", &lanes, head_only);
            }
            "/api/local/packs" => {
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                return write_json(
                    &mut stream,
                    "200 OK",
                    &local_packs_json(&checked_at, &st.pack_states, ctx.scenario),
                    head_only,
                );
            }
            "/api/local/watch" => {
                let body = json!({
                    "project": query_param(query, "project"),
                    "sessions": [],
                    "tmux": false,
                    "supported": false
                });
                return write_json(&mut stream, "200 OK", &body, head_only);
            }
            "/api/local/sessions" => {
                if let Some((status, body)) = query_param(query, "all").and_then(|_| all_sessions::answer(query)) {
                    return write_json(&mut stream, status, &body, head_only);
                }
                let raw_folder = query_param(query, "folder");
                let folder = match raw_folder {
                    Some(raw) => raw.trim().to_string(),
                    None => "/home/user/demo-repo".to_string(),
                };
                if folder.is_empty()
                    || folder.contains("does-not-exist")
                    || folder.contains("nonexistent")
                    || folder.contains("missing")
                {
                    return write_json(
                        &mut stream,
                        "400 Bad Request",
                        &json!({
                            "error": "Choose an existing folder.",
                            "code": "bad_request"
                        }),
                        head_only,
                    );
                }
                let limit = query_param(query, "limit")
                    .and_then(|s| s.parse::<usize>().ok())
                    .map(|n| n.clamp(1, 100))
                    .unwrap_or(20);
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                return write_json(
                    &mut stream,
                    "200 OK",
                    &local_sessions_json(&checked_at, &folder, limit, &st.ended_sessions),
                    head_only,
                );
            }
            "/api/local/update-status" => {
                return write_json(
                    &mut stream,
                    "200 OK",
                    &local_update_status_json(),
                    head_only,
                );
            }
            _ => {
                if let Some(rest) = path.strip_prefix("/api/local/packs/") {
                    if let Some(pack_id) = rest.strip_suffix("/plan") {
                        if !pack_id.is_empty() && !pack_id.contains('/') {
                            let without_local = matches!(
                                query_param(query, "without_local_model")
                                    .as_deref()
                                    .map(str::to_ascii_lowercase)
                                    .as_deref(),
                                Some("1" | "true" | "yes")
                            );
                            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(plan) =
                                local_pack_plan_json(&checked_at, pack_id, without_local, &st.pack_states)
                            {
                                return write_json(&mut stream, "200 OK", &plan, head_only);
                            }
                            return write_json(
                                &mut stream,
                                "404 Not Found",
                                &json!({ "error": format!("Unknown pack '{pack_id}'.") }),
                                head_only,
                            );
                        }
                    }
                    if let Some(job_id) = rest.strip_prefix("jobs/") {
                        if !job_id.is_empty() && !job_id.contains('/') {
                            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                            let matches_job = st
                                .active_pack_job
                                .as_ref()
                                .is_some_and(|j| j.job_id == job_id);
                            if !matches_job {
                                return write_json(
                                    &mut stream,
                                    "404 Not Found",
                                    &json!({ "error": format!("Setup job '{job_id}' was not found.") }),
                                    head_only,
                                );
                            }
                            let (finished_pack, report) = {
                                let job = st.active_pack_job.as_mut().unwrap();
                                if job.state == "running" {
                                    job.polls += 1;
                                    if job.polls >= 4 {
                                        job.state = "done".to_string();
                                    }
                                }
                                let rep = preview_pack_job_json(job, &checked_at);
                                let fin = if job.state == "done" {
                                    Some(job.pack_id.clone())
                                } else {
                                    None
                                };
                                (fin, rep)
                            };
                            if let Some(pid) = finished_pack {
                                st.pack_states.insert(pid, json!({ "state": "ready" }));
                            }
                            return write_json(&mut stream, "200 OK", &report, head_only);
                        }
                    }
                }
            }
        }
    }

    // --- Static web assets ---
    if is_get {
        if path == "/favicon.ico" {
            return write_response(&mut stream, "204 No Content", "image/x-icon", b"", true);
        }
        if let Some((kind, bytes)) = ctx.web_asset(path) {
            return write_response(&mut stream, "200 OK", kind, bytes, head_only);
        }
    }

    write_response(
        &mut stream,
        "404 Not Found",
        "text/plain; charset=utf-8",
        b"Not found",
        head_only,
    )
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Clients that do not ask for separate notices find them in the text, as in the daemon.
fn notices_in_text(message: &mut Value) {
    let texts: Vec<_> = message["notices"].as_array().into_iter().flatten().filter_map(|n| n["text"].as_str()).collect();
    if message["sender"] != "user" && !texts.is_empty() {
        message["content"] = format!("{}\n\n{}", message["content"].as_str().unwrap_or(""), texts.join("\n")).into();
    }
}

fn query_param(query: &str, name: &str) -> Option<String> {
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            if k == name {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn canned_reply_markdown(user_text: &str) -> String {
    let lower = user_text.to_ascii_lowercase();
    if lower.contains("3d scene") || lower.contains("artifact") || lower.contains("render a ") {
        return format!(
            "Rendered your preview for **\"{user_text}\"**.\n\n\
             ![Rendered scene preview](/api/files/artifact?path=%2Fhome%2Fuser%2Fdemo-repo%2Frender.png)\n\n\
             You can also grab the source file: [scene.blend](/api/files/artifact?path=%2Fhome%2Fuser%2Fdemo-repo%2Fscene.blend).\n"
        );
    }
    format!(
        "Here is a quick summary for **\"{user_text}\"**.\n\n\
         ### Current status\n\n\
         - **Active run:** `Fix the flaky login test in web-app` is in the Build stage.\n\
         - **Waiting for you:** `Plan the settings page refactor` needs your approval to continue.\n\
         - **Held back:** `Clean up unused database indexes` stopped during safety checks.\n\n\
         ### Suggested next steps\n\n\
         1. Review the waiting settings page refactor plan.\n\
         2. Check the held-back database migration guardrail.\n\n\
         | Run | Status | What happened |\n\
         | --- | --- | --- |\n\
         | Fix the flaky login test in web-app | Running | Running the login integration test suite in demo-repo. |\n\
         | Plan the settings page refactor | Waiting for you | Proposed plan is ready for review before editing files. |\n\
         | Clean up unused database indexes | Held back | Touched a protected production migration file outside scope. |\n\n\
         You can inspect the full timeline on the [Runs page](#/runs), or run:\n\n\
         ```bash\n\
         wb status\n\
         ```\n"
    )
}

fn record_canned_turn(
    ctx: &ServerContext,
    dot_id: &str,
    thread_id: &str,
    user_text: &str,
    separate_notices: bool,
    input: &Value,
) -> Value {
    let reply_text = canned_reply_markdown(user_text);
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let user_id = st.next_msg_id;
    st.next_msg_id += 1;
    let reply_id = st.next_msg_id;
    st.next_msg_id += 1;

    if let Some(from) = input["replace_from"].as_i64() {
        st.messages.retain(|m| m["dot_id"] != dot_id || m["thread_id"] != thread_id || m["id"].as_i64() < Some(from));
    }
    let files: Vec<Value> = input["files"].as_array().into_iter().flatten()
        .filter_map(|id| Some(st.chat_files.get(id.as_str()?)?.0.clone())).collect();
    st.messages.push(json!({
        "files": files,
        "id": user_id,
        "dot_id": dot_id,
        "thread_id": thread_id,
        "sender": "user",
        "model_used": "",
        "route_engine":input["chat_engine"],
        "route_plugins":input["route"]["plugins"]["accounts"].as_array()
            .or_else(|| input["route"]["plugins"]["native"]["accounts"].as_array()),
        "route_native":input["route"]["plugins"]["native"].as_object(),
        "route_profile":input["route"]["profile_id"].as_str().filter(|id| *id != "default"),
        "content": user_text,
        "created_at": "2026-12-03T16:40:01Z"
    }));
    let mut saved = json!({
        "id": reply_id,
        "dot_id": dot_id,
        "thread_id": thread_id,
        "sender": "assistant",
        "model_used": "demo-model",
        "content": reply_text,
        "tools_used": [
            {
                "name": "read_page",
                "summary": "Read Workbench runs overview page",
                "failed": false,
                "duration_ms": 340
            },
            {
                "name": "read_page",
                "summary": "Read waiting approvals page",
                "failed": true,
                "duration_ms": 120
            },
            {
                "name": "open_skill",
                "summary": "Opened daily-status skill",
                "failed": false,
                "duration_ms": 85
            }
        ],
        "tools_used_omitted": 2,
        "created_at": "2026-12-03T16:40:03Z"
    });
    let selected = input["route"]["profile_id"].as_str().and_then(|id| id.strip_prefix("shared:"))
        .and_then(|id| st.shared_providers.iter().find(|row| row["id"] == id));
    if let Some(row) = selected {
        saved["model_used"] = row["model"].clone();
    } else if separate_notices {
        if let Some(obj) = saved.as_object_mut() {
            obj.insert(
                "notices".into(),
                json!([
                    {
                        "kind": "backup_model",
                        "text": "Answered with the backup model while the primary model was busy."
                    },
                    {
                        "kind": "draft_saved",
                        "text": "Saved a draft summary for your review."
                    },
                    {
                        "kind": "needs_approval",
                        "text": "Asked for your approval before continuing the paused run."
                    }
                ]),
            );
        }
    }
    st.messages.push(saved.clone());
    if let Some(thread) = st
        .threads
        .iter_mut()
        .find(|t| t["id"].as_str() == Some(thread_id) && t["dot_id"].as_str() == Some(dot_id))
    {
        thread["updated_at"] = json!("2026-12-03T16:40:03Z");
    }
    saved
}

fn stream_canned_chat(
    stream: &mut TcpStream,
    ctx: &ServerContext,
    dot_id: &str,
    thread_id: &str,
    user_text: &str,
    separate_notices: bool,
    input: &Value,
) -> io::Result<()> {
    let chat_mode = input["chat_mode"].as_str().unwrap_or("chat");
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/event-stream; charset=utf-8\r\n\
         Content-Security-Policy: {CSP}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n\r\n"
    );
    stream.write_all(header.as_bytes())?;
    stream.flush()?;

    let turn_id = "turn-preview-1";
    // The question gets the next number when the turn is recorded below.
    let question = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).next_msg_id;
    write_sse_event(stream, "started", &json!({ "turn_id": turn_id, "message_id": question }))?;
    let steps = [
        (
            1,
            "tool",
            "Checking Workbench runs",
            vec![],
        ),
        (
            2,
            "tool",
            "Checking waiting approvals",
            vec![json!({ "label": "Checked Workbench runs", "kind": "source_done", "secs": 1 })],
        ),
        (
            3,
            "model",
            "Writing answer",
            vec![
                json!({ "label": "Checked waiting approvals", "kind": "source_done", "secs": 1 }),
                json!({ "label": "Checked Workbench runs", "kind": "source_done", "secs": 1 }),
            ],
        ),
    ];

    for (seq, state_name, step_label, recent) in steps {
        let payload = json!({
            "turn_id": turn_id,
            "dot_id": dot_id,
            "thread_id": thread_id,
            "seq": seq,
            "state": state_name,
            "running": true,
            "outcome": null,
            "step": step_label,
            "tool": if state_name == "tool" { json!("Workbench") } else { Value::Null },
            "model": "demo-model",
            "source": "Workbench",
            "started_at": "2026-12-03T16:40:01.000Z",
            "quiet_since": "2026-12-03T16:40:01.000Z",
            "recent": recent,
        });
        write_sse_event(stream, "activity", &payload)?;
        thread::sleep(Duration::from_millis(80));
    }

    let lower_text = user_text.to_ascii_lowercase();
    if chat_mode == "plan" || lower_text.contains("clarifying questions") {
        let todo_payload = json!({
            "items": [
                { "id": "1", "title": "Inspect current project setup", "status": "done" },
                { "id": "2", "title": "Confirm preferences with you", "status": "in_progress" },
                { "id": "3", "title": "Draft the implementation plan", "status": "pending" }
            ]
        });
        write_sse_event(stream, "todo", &todo_payload)?;

        let batch = {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let seq = st.next_question_batch_id;
            st.next_question_batch_id += 1;
            let b = json!({
                "id": format!("qb-plan-{seq}"),
                "dot_id": dot_id,
                "thread_id": thread_id,
                "title": "Quick choices before planning",
                "intro": "Pick your preferences so the plan fits your setup.",
                "questions": [
                    {
                        "id": "scope",
                        "header": "Scope",
                        "prompt": "How broad should this change be?",
                        "options": [
                            { "id": "minimal", "label": "Minimal fix", "description": "Touch as few files as possible", "recommended": true },
                            { "id": "refactor", "label": "Full cleanup", "description": "Clean up adjacent helpers too", "recommended": false }
                        ],
                        "multi_select": false,
                        "allow_other": true
                    }
                ]
            });
            st.pending_questions.push(b.clone());
            b
        };
        write_sse_event(
            stream,
            "questions",
            &json!({ "batch": batch, "dot_id": dot_id, "thread_id": thread_id }),
        )?;
    }
    if lower_text.contains("approval") {
        // "... workbench run ...": a run waiting for approval, whose folder and agent can change.
        let is_run = lower_text.contains("workbench run");
        let is_raw_shell = !is_run
            && (lower_text.contains("raw shell") || lower_text.contains("no session allow"));
        let is_scoped_app = !is_run
            && !is_raw_shell
            && (lower_text.contains("calculator") || lower_text.contains("scoped"));
        let should_wait = is_run || is_raw_shell || is_scoped_app || lower_text.contains("wait");
        let already_session_allowed = if is_scoped_app {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.session_allows
                .get(&(dot_id.to_string(), thread_id.to_string()))
                .is_some_and(|list| {
                    list.iter()
                        .any(|entry| entry["allow_key"].as_str() == Some(PREVIEW_SCOPED_APP_KEY))
                })
        } else {
            false
        };
        if !already_session_allowed {
        let card_id = if is_run {
            "apr-run-wait-01"
        } else if is_raw_shell {
            "apr-harness-nosession-01"
        } else if is_scoped_app {
            "apr-harness-scoped-01"
        } else if should_wait {
            "apr-harness-wait-01"
        } else {
            "apr-harness-01"
        };
        let cmd = if is_raw_shell {
            "bash -lc 'echo workspace-check'"
        } else if is_scoped_app {
            "open -a Calculator"
        } else {
            "cargo test --workspace -- --nocapture --test-threads=1"
        };
        let run_task = "Make a small terminal game";
        let (card_title, card_body) = if is_run {
            (
                "Start a Workbench run in demo-repo".to_string(),
                format!("Repository: demo-repo (/home/user/demo-repo)\nAgent: Gemini on Vertex\nWorkflow: explain-loop\nTask: {run_task}"),
            )
        } else if is_scoped_app {
            ("Open Calculator?".to_string(), format!("Command:\n{cmd}"))
        } else {
            ("Run a command?".to_string(), format!("Command:\n{cmd}"))
        };
        let payload_json = if is_run {
            let policy = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).route_policy.clone();
            let profile = if policy == "agy-only" { "agy-cli" } else { PREVIEW_FILE_PROFILE };
            json!({
                "tool": "start_workbench_run",
                "summary": card_title,
                "detail": card_body,
                "workspace": "/home/user/demo-repo",
                "dot_id": dot_id,
                "thread_id": thread_id,
                "turn_id": turn_id,
                "run": { "repo": "/home/user/demo-repo", "profile": profile, "workflow": "explain-loop", "policy": policy, "task": run_task },
            })
        } else if is_scoped_app {
            json!({
                "tool": "run_command",
                "summary": "Open Calculator?",
                "command": cmd,
                "folder": "/home/user/demo-repo",
                "why": "Opening a local app needs your approval.",
                "detail": cmd,
                "workspace": "/home/user/demo-repo",
                "dot_id": dot_id,
                "thread_id": thread_id,
                "turn_id": turn_id,
                "session_allow_key": SCOPED_CARD_KEY,
                "session_allow_label": PREVIEW_SCOPED_APP_LABEL,
            })
        } else {
            json!({
                "tool": "run_command",
                "summary": "Run a command?",
                "command": cmd,
                "folder": "/home/user/demo-repo",
                "why": "This chat asks before every change and command.",
                "detail": cmd,
                "workspace": "/home/user/demo-repo",
                "dot_id": dot_id,
                "thread_id": thread_id,
                "turn_id": turn_id,
            })
        }
        .to_string();
        let card_id = {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            // Repeat requests need distinct cards. A previous decision belongs
            // to its original turn, even when the new prompt uses the same tool.
            let id = if st.approvals.iter().any(|a| a["id"] == card_id) {
                format!("{card_id}-{}", st.approvals.len())
            } else {
                card_id.to_owned()
            };
            st.approvals.push(json!({
                "id": id,
                "dedupe_key": format!("harness-tool:{id}"),
                "source_dot": dot_id,
                "kind": "harness_tool",
                "title": card_title,
                "body": card_body,
                "action_payload_json": payload_json,
                "status": "pending",
                "created_at": "2026-12-03T16:39:00Z",
                "decided_at": null,
                "decision_note": null,
                "decided_by": null,
                "decided_via": null,
                "execution": null
            }));
            id
        };
        let approval_activity = json!({
            "turn_id": turn_id,
            "dot_id": dot_id,
            "thread_id": thread_id,
            "seq": 3,
            "state": "approval",
            "approval_id": card_id,
            "running": true,
            "outcome": null,
            "step": "Waiting for your approval",
            "tool": if is_run { "start_workbench_run" } else { "run_command" },
            "model": "demo-model",
            "source": null,
            "started_at": "2026-12-03T16:40:01.000Z",
            "quiet_since": "2026-12-03T16:40:02.000Z",
            "recent": [
                { "label": "Checked Workbench runs", "kind": "source_done", "secs": 1 }
            ]
        });
        write_sse_event(stream, "activity", &approval_activity)?;
        if should_wait {
            // A run's card has two choices to make before approving: it waits longer.
            for _ in 0..(if is_run { 400 } else { 80 }) {
                let decided = {
                    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.approvals
                        .iter()
                        .find(|a| a["id"] == card_id)
                        .and_then(|a| a["status"].as_str())
                        .is_some_and(|s| s != "pending")
                };
                if decided {
                    break;
                }
                thread::sleep(Duration::from_millis(30));
            }
        } else {
            thread::sleep(Duration::from_millis(120));
        }
        }
    }

    let saved = record_canned_turn(ctx, dot_id, thread_id, user_text, separate_notices, input);
    let full_text = saved["content"].as_str().unwrap_or("");
    let chunks: Vec<&str> = full_text.split("\n\n").collect();
    for (idx, part) in chunks.iter().enumerate() {
        let piece = if idx + 1 < chunks.len() {
            format!("{part}\n\n")
        } else {
            (*part).to_string()
        };
        write_sse_event(stream, "chunk", &json!({ "delta": piece }))?;
        thread::sleep(Duration::from_millis(45));
    }

    let final_activity = json!({
        "turn_id": turn_id,
        "dot_id": dot_id,
        "thread_id": thread_id,
        "seq": 4,
        "state": "done",
        "running": false,
        "outcome": "done",
        "step": "Answered",
        "tool": null,
        "model": "demo-model",
        "source": null,
        "started_at": "2026-12-03T16:40:01.000Z",
        "quiet_since": "2026-12-03T16:40:03.000Z",
        "recent": [
            { "label": "Drafted summary with demo-model", "kind": "model", "secs": 1 },
            { "label": "Checked waiting approvals", "kind": "source_done", "secs": 1 },
            { "label": "Checked Workbench runs", "kind": "source_done", "secs": 1 }
        ]
    });
    write_sse_event(stream, "activity", &final_activity)?;
    write_sse_event(
        stream,
        "reply",
        &json!({
            "reply": saved,
            "tools_used": saved["tools_used"],
            "tools_used_omitted": saved["tools_used_omitted"],
            "adc_needs_reauth": false
        }),
    )?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

fn write_sse_event(stream: &mut TcpStream, name: &str, payload: &Value) -> io::Result<()> {
    let line = format!("event: {name}\ndata: {payload}\n\n");
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn local_hardware_json(checked_at: &str) -> Value {
    json!({
        "checked_at": checked_at,
        "hardware": {
            "schema": 1,
            "os": "linux",
            "arch": "x86_64",
            "cpu": "Demo 8-Core Processor",
            "cpu_cores": 8,
            "ram_gib": 32.0,
            "ram_free_gib": 21.4,
            "unified": false,
            "gpus": [
                {
                    "name": "Demo Graphics 16 GB",
                    "vendor": "amd",
                    "vram_gib": 16.0,
                    "free_gib": 14.2,
                    "backend": "vulkan",
                    "unified": false,
                    "discrete": true
                }
            ],
            "primary": 0,
            "gpu_vendor": "amd",
            "backend": "vulkan",
            "memory_kind": "vram",
            "memory_gib": 16.0,
            "free_gib": 14.2,
            "working_set_gib": null,
            "working_set_source": null,
            "label": "Demo Graphics 16 GB · 16.0 GiB VRAM (Vulkan)",
            "unknown": [],
            "notes": ["Vulkan compute driver detected and ready for local models."]
        }
    })
}

fn local_doctor_json(checked_at: &str, scenario: PreviewScenario) -> Value {
    match scenario {
        PreviewScenario::NothingSetUp => json!({
            "checked_at": checked_at,
            "rows": [
                {
                    "id": "git",
                    "title": "Git",
                    "status": "ok",
                    "detail": "git 2.47.0 is installed and ready.",
                    "fix": ""
                },
                {
                    "id": "storage",
                    "title": "Disk space",
                    "status": "ok",
                    "detail": "118 GiB free on the local models volume.",
                    "fix": ""
                },
                {
                    "id": "gpu",
                    "title": "Graphics acceleration",
                    "status": "ok",
                    "detail": "Vulkan device Demo Graphics 16 GB (16.0 GiB VRAM) is available.",
                    "fix": ""
                },
                {
                    "id": "cli-omp",
                    "title": "OMP",
                    "status": "skip",
                    "detail": "Not installed.",
                    "fix": "Install OMP from its vendor install page."
                },
                {
                    "id": "cli-claude-code",
                    "title": "Claude Code",
                    "status": "skip",
                    "detail": "Not installed.",
                    "fix": "Install Claude Code from its vendor install page."
                },
                {
                    "id": "cli-codex",
                    "title": "Codex",
                    "status": "skip",
                    "detail": "Not installed.",
                    "fix": "Install Codex from its vendor install page."
                },
                {
                    "id": "agents",
                    "title": "Agent programs",
                    "status": "skip",
                    "detail": "None installed. Eva Native works without one.",
                    "fix": "To add one, open First steps → Set up OMP or Pi."
                },
                {
                    "id": "google-signin",
                    "title": "Google sign-in",
                    "status": "warn",
                    "detail": "No Google sign-in is saved on this computer.",
                    "fix": "Run: gcloud auth application-default login"
                }
            ],
            "counts": {
                "ok": 3,
                "warn": 1,
                "fail": 1,
                "skip": 3
            }
        }),
        PreviewScenario::ModelFoundNoLane => json!({
            "checked_at": checked_at,
            "rows": [
                {
                    "id": "git",
                    "title": "Git",
                    "status": "ok",
                    "detail": "git 2.47.0 is installed and ready.",
                    "fix": ""
                },
                {
                    "id": "storage",
                    "title": "Disk space",
                    "status": "ok",
                    "detail": "118 GiB free on the local models volume.",
                    "fix": ""
                },
                {
                    "id": "gpu",
                    "title": "Graphics acceleration",
                    "status": "ok",
                    "detail": "Vulkan device Demo Graphics 16 GB (16.0 GiB VRAM) is available.",
                    "fix": ""
                },
                {
                    "id": "cli-omp",
                    "title": "OMP",
                    "status": "ok",
                    "detail": "19.1.0 at /usr/local/bin/omp",
                    "fix": ""
                },
                {
                    "id": "cli-claude-code",
                    "title": "Claude Code",
                    "status": "skip",
                    "detail": "Not installed.",
                    "fix": "Install Claude Code from its vendor install page."
                },
                {
                    "id": "cli-codex",
                    "title": "Codex",
                    "status": "skip",
                    "detail": "Not installed.",
                    "fix": "Install Codex from its vendor install page."
                },
                {
                    "id": "agents",
                    "title": "Agent programs",
                    "status": "ok",
                    "detail": "1 of 3 installed.",
                    "fix": ""
                },
                {
                    "id": "google-signin",
                    "title": "Google sign-in",
                    "status": "ok",
                    "detail": "Working.",
                    "fix": ""
                }
            ],
            "counts": {
                "ok": 6,
                "warn": 0,
                "fail": 0,
                "skip": 2
            }
        }),
        PreviewScenario::Default | PreviewScenario::AllDone => json!({
            "checked_at": checked_at,
            "rows": [
                {
                    "id": "git",
                    "title": "Git",
                    "status": "ok",
                    "detail": "git 2.47.0 is installed and ready.",
                    "fix": ""
                },
                {
                    "id": "storage",
                    "title": "Disk space",
                    "status": "ok",
                    "detail": "118 GiB free on the local models volume.",
                    "fix": ""
                },
                {
                    "id": "gpu",
                    "title": "Graphics acceleration",
                    "status": "ok",
                    "detail": "Vulkan device Demo Graphics 16 GB (16.0 GiB VRAM) is available.",
                    "fix": ""
                },
                {
                    "id": "vault",
                    "title": "Credential vault",
                    "status": "warn",
                    "detail": "System keyring is locked; vendor tools will prompt when needed.",
                    "fix": "Unlock your desktop keyring or sign in to each vendor CLI directly."
                },
                {
                    "id": "state_dir_perms",
                    "title": "Eva folder permissions",
                    "status": "warn",
                    "detail": "/home/user/.eva is readable by other users on this computer.",
                    "fix": "Run: chmod 700 /home/user/.eva"
                },
                {
                    "id": "model_server",
                    "title": "Local model server",
                    "status": "ok",
                    "detail": "Found 1 running server on localhost.",
                    "fix": ""
                },
                {
                    "id": "cli-omp",
                    "title": "OMP",
                    "status": "ok",
                    "detail": "19.1.0 at /usr/local/bin/omp",
                    "fix": ""
                },
                {
                    "id": "cli-claude-code",
                    "title": "Claude Code",
                    "status": "ok",
                    "detail": "1.0.12 at /usr/local/bin/claude",
                    "fix": ""
                },
                {
                    "id": "cli-codex",
                    "title": "Codex",
                    "status": "skip",
                    "detail": "Not installed.",
                    "fix": "Install Codex from its vendor install page."
                },
                {
                    "id": "agents",
                    "title": "Agent programs",
                    "status": "ok",
                    "detail": "2 of 3 installed.",
                    "fix": ""
                },
                {
                    "id": "google-signin",
                    "title": "Google sign-in",
                    "status": "ok",
                    "detail": "Working.",
                    "fix": ""
                }
            ],
            "counts": {
                "ok": 8,
                "warn": 2,
                "fail": 0,
                "skip": 1
            }
        }),
    }
}

/// The first rows of the list behind /login. The whole list comes from Eva herself.
fn local_sign_ins_json() -> Value {
    let row = |id: &str, name: &str, about: &str, kind: &str, state: &str| json!({
        "id": id, "name": name, "about": about, "words": [], "rare": false, "kind": kind, "ready": false, "state": state, "note": "",
    });
    let mut rows = vec![
        row("chatgpt", "ChatGPT", "your plan, in the browser", "chatgpt", "sign in"),
        row("claude", "Claude Code", "your Claude plan", "program", "sign in"),
        row("openrouter", "OpenRouter", "many models, in the browser", "openrouter", "sign in"),
        row("gemini", "Google Gemini", "a key", "key", "paste a key"),
        row("key", "Another key", "Eva finds its service", "any_key", "paste a key"),
        row("local", "This computer", "Ollama, LM Studio and others", "local", "see what runs here"),
        row("copilot", "GitHub Copilot", "your plan, its own program", "program", "not installed"),
        row("address", "Another address", "any service, by its address", "address", "paste an address"),
    ];
    rows[0]["agent"] = json!("codex");
    rows[0]["words"] = json!(["gpt", "codex", "plus", "pro", "openai"]);
    rows[0]["accounts"] = json!([]);
    rows[0]["own"] = json!([]);
    rows[1]["agent"] = json!("claude");
    rows[1]["words"] = json!(["opus", "sonnet", "max", "pro"]);
    rows[1]["note"] = json!("A Claude plan answers only through Claude Code, Anthropic's own program.");
    rows[6]["rare"] = json!(true);
    rows[6]["words"] = json!(["github"]);
    rows[6]["acp"] = json!(true);
    rows[6]["agent"] = json!("copilot");
    rows[6]["installed"] = json!(false);
    rows[6]["install"] = json!("curl -fsSL https://gh.io/copilot-install | bash");
    rows[6]["install_page"] = json!("https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli");
    rows[6]["login"] = json!("copilot login");
    rows[6]["inside"] = json!("");
    rows[6]["inside_out"] = json!("/logout");
    rows[6]["logout"] = json!("copilot");
    rows[6]["preset"] = json!("");
    rows[7]["rare"] = json!(true);
    rows[7]["words"] = json!(["custom", "server", "url", "openai compatible", "base url", "endpoint"]);
    json!({ "sign_ins": rows, "preview": true })
}

fn local_servers_json(checked_at: &str, scenario: PreviewScenario) -> Value {
    if scenario == PreviewScenario::NothingSetUp {
        return json!({
            "checked_at": checked_at,
            "endpoints": [],
            "hints": [
                {
                    "id": "local_only",
                    "text": "Only servers listening on this computer (127.0.0.1) are checked here."
                }
            ]
        });
    }
    json!({
        "checked_at": checked_at,
        "endpoints": [
            {
                "base": "http://127.0.0.1:11434",
                "port": 11434,
                "kind": "ollama",
                "label": "Ollama (127.0.0.1:11434)",
                "auth": "none",
                "models": [
                    {
                        "id": "qwen2.5-coder:14b",
                        "context": 32768,
                        "loaded": true
                    },
                    {
                        "id": "llama3.2:3b",
                        "context": 16384,
                        "loaded": false
                    }
                ],
                "protocols": {
                    "openai": true,
                    "anthropic": false,
                    "ollama": true
                },
                "compat": {},
                "warnings": [],
                "connection_id": ""
            }
        ],
        "hints": [
            {
                "id": "local_only",
                "text": "Only servers listening on this computer (127.0.0.1) are checked here."
            }
        ]
    })
}

fn local_recommendation_json(checked_at: &str) -> Value {
    json!({
        "checked_at": checked_at,
        "hardware": {
            "backend": "vulkan",
            "ram_gib": 32.0,
            "memory_gib": 16.0,
            "free_gib": 14.2,
            "working_set_gib": null,
            "gpu_vendor": "amd",
            "unknown": [],
            "notes": []
        },
        "recommendation": {
            "pick": {
                "id": "qwen2.5-coder-14b-q4",
                "model": "qwen2.5-coder:14b",
                "label": "Qwen 2.5 Coder 14B (Q4)",
                "engine": "llama.cpp",
                "licence_note": "Apache-2.0",
                "backends": ["cuda", "vulkan", "metal"],
                "min_memory_gib": 12,
                "rank": 1,
                "status": "measured",
                "settings": {
                    "context": 32768
                },
                "sizing": {
                    "fit": "comfortable",
                    "need_gib": 10.4,
                    "budget_gib": 14.2,
                    "headroom_gib": 3.8,
                    "context": 32768
                }
            },
            "alternatives": [
                {
                    "id": "llama-3.2-3b-q8",
                    "model": "llama3.2:3b",
                    "label": "Llama 3.2 3B (Fast)",
                    "engine": "llama.cpp",
                    "licence_note": "Llama 3.2 Community",
                    "backends": ["cuda", "vulkan", "metal", "cpu"],
                    "min_memory_gib": 4,
                    "rank": 2,
                    "status": "measured",
                    "settings": {
                        "context": 16384
                    },
                    "sizing": {
                        "fit": "comfortable",
                        "need_gib": 3.6,
                        "budget_gib": 14.2,
                        "headroom_gib": 10.6,
                        "context": 16384
                    }
                }
            ],
            "backend": "vulkan",
            "sizing_backend": "vulkan",
            "budget": {
                "kind": "vram",
                "total_gib": 16.0,
                "usable_gib": 14.2,
                "rule": "Leaves headroom for the desktop and display.",
                "overhead_gib": 1.8
            },
            "reason": "Fits comfortably in your 16.0 GiB Vulkan GPU with 3.8 GiB to spare at 32k context, and has reliable tool calling.",
            "warnings": []
        }
    })
}

fn local_models_json(checked_at: &str) -> Value {
    json!({
        "checked_at": checked_at,
        "library": "/home/user/.eva/models",
        "meta": {
            "schema": 1,
            "updated": "2026-12-01",
            "engine_build": "preview"
        },
        "models": [
            {
                "id": "qwen2.5-coder-32b-q4-cuda",
                "model": "qwen2.5-coder:32b",
                "label": "Qwen 2.5 Coder 32B (Q4)",
                "repo": "demo-org/qwen2.5-coder-32b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "licence_note": "Open licence",
                "backends": ["cuda"],
                "min_memory_gib": 24.0,
                "rank": 3,
                "status": "measured",
                "tool_calling": "strong",
                "why": "Higher accuracy for large repositories when 24 GiB+ memory is available.",
                "settings": { "context": 32768 },
                "kv": "q8_0",
                "extras": [],
                "files": [],
                "installed": false,
                "model_path": "/home/user/.eva/models/qwen2.5-coder-32b-q4.gguf",
                "have_bytes": 0_u64,
                "total_bytes": 19_864_223_744_u64
            },
            {
                "id": "qwen2.5-coder-32b-q4-vulkan",
                "model": "qwen2.5-coder:32b",
                "label": "Qwen 2.5 Coder 32B (Q4)",
                "repo": "demo-org/qwen2.5-coder-32b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "licence_note": "Open licence",
                "backends": ["vulkan"],
                "min_memory_gib": 24.0,
                "rank": 3,
                "status": "measured",
                "tool_calling": "strong",
                "why": "Higher accuracy for large repositories when 24 GiB+ memory is available.",
                "settings": { "context": 32768 },
                "kv": "q8_0",
                "extras": [],
                "files": [],
                "installed": false,
                "model_path": "/home/user/.eva/models/qwen2.5-coder-32b-q4.gguf",
                "have_bytes": 0_u64,
                "total_bytes": 19_864_223_744_u64
            },
            {
                "id": "qwen2.5-coder-14b-q4-cuda",
                "model": "qwen2.5-coder:14b",
                "label": "Qwen 2.5 Coder 14B (Q4)",
                "repo": "demo-org/qwen2.5-coder-14b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "licence_note": "Open licence",
                "backends": ["cuda"],
                "min_memory_gib": 12.0,
                "rank": 1,
                "status": "measured",
                "tool_calling": "strong",
                "why": "Strong coding and tool calling for mid-size GPUs.",
                "settings": { "context": 32768 },
                "kv": "q8_0",
                "extras": [],
                "files": [],
                "installed": true,
                "model_path": "/home/user/.eva/models/qwen2.5-coder-14b-q4.gguf",
                "have_bytes": 9_126_805_504_u64,
                "total_bytes": 9_126_805_504_u64
            },
            {
                "id": "qwen2.5-coder-14b-q4",
                "model": "qwen2.5-coder:14b",
                "label": "Qwen 2.5 Coder 14B (Q4)",
                "repo": "demo-org/qwen2.5-coder-14b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "licence_note": "Open licence",
                "backends": ["vulkan"],
                "min_memory_gib": 12.0,
                "rank": 1,
                "status": "measured",
                "tool_calling": "strong",
                "why": "Strong coding and tool calling for mid-size GPUs.",
                "settings": { "context": 32768 },
                "kv": "q8_0",
                "extras": [],
                "files": [],
                "installed": true,
                "model_path": "/home/user/.eva/models/qwen2.5-coder-14b-q4.gguf",
                "have_bytes": 9_126_805_504_u64,
                "total_bytes": 9_126_805_504_u64
            },
            {
                "id": "qwen2.5-coder-14b-q4-metal",
                "model": "qwen2.5-coder:14b",
                "label": "Qwen 2.5 Coder 14B (Q4)",
                "repo": "demo-org/qwen2.5-coder-14b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Apache-2.0",
                "licence_note": "Open licence",
                "backends": ["metal"],
                "min_memory_gib": 12.0,
                "rank": 1,
                "status": "measured",
                "tool_calling": "strong",
                "why": "Strong coding and tool calling for mid-size GPUs.",
                "settings": { "context": 32768 },
                "kv": "q8_0",
                "extras": [],
                "files": [],
                "installed": true,
                "model_path": "/home/user/.eva/models/qwen2.5-coder-14b-q4.gguf",
                "have_bytes": 9_126_805_504_u64,
                "total_bytes": 9_126_805_504_u64
            },
            {
                "id": "llama-3.2-3b-q8",
                "model": "llama3.2:3b",
                "label": "Llama 3.2 3B (Fast)",
                "repo": "demo-org/llama-3.2-3b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Llama-3.2",
                "licence_note": "Community licence",
                "backends": ["vulkan"],
                "min_memory_gib": 4.0,
                "rank": 2,
                "status": "measured",
                "tool_calling": "good",
                "why": "Quick answers on almost any machine, including CPU-only setups.",
                "settings": { "context": 16384 },
                "kv": "f16",
                "extras": [],
                "files": [],
                "installed": true,
                "model_path": "/home/user/.eva/models/llama-3.2-3b-q8.gguf",
                "have_bytes": 3_435_973_836_u64,
                "total_bytes": 3_435_973_836_u64
            },
            {
                "id": "llama-3.2-3b-q8-cpu",
                "model": "llama3.2:3b",
                "label": "Llama 3.2 3B (Fast)",
                "repo": "demo-org/llama-3.2-3b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Llama-3.2",
                "licence_note": "Community licence",
                "backends": ["cpu"],
                "min_memory_gib": 4.0,
                "rank": 2,
                "status": "measured",
                "tool_calling": "good",
                "why": "Quick answers on almost any machine, including CPU-only setups.",
                "settings": { "context": 16384 },
                "kv": "f16",
                "extras": [],
                "files": [],
                "installed": true,
                "model_path": "/home/user/.eva/models/llama-3.2-3b-q8.gguf",
                "have_bytes": 3_435_973_836_u64,
                "total_bytes": 3_435_973_836_u64
            },
            {
                "id": "llama-3.2-3b-q8-metal",
                "model": "llama3.2:3b",
                "label": "Llama 3.2 3B (Fast)",
                "repo": "demo-org/llama-3.2-3b-gguf",
                "revision": "main",
                "engine": "llama.cpp",
                "licence": "Llama-3.2",
                "licence_note": "Community licence",
                "backends": ["metal"],
                "min_memory_gib": 4.0,
                "rank": 2,
                "status": "measured",
                "tool_calling": "good",
                "why": "Quick answers on almost any machine, including CPU-only setups.",
                "settings": { "context": 16384 },
                "kv": "f16",
                "extras": [],
                "files": [],
                "installed": false,
                "model_path": "/home/user/.eva/models/llama-3.2-3b-q8.gguf",
                "have_bytes": 0_u64,
                "total_bytes": 3_435_973_836_u64
            }
        ]
    })
}

/// Adds the FreeHand connection fields (kept with the Build preview state) to a harness settings answer.
fn with_freehand_fields(mut out: Value, fields: Value) -> Value {
    if let (Some(fh), Some(extra)) = (out["freehand"].as_object_mut(), fields.as_object()) {
        for (k, v) in extra {
            fh.insert(k.clone(), v.clone());
        }
    }
    out
}

fn preview_harness_settings_json(st: &PreviewState, scenario: PreviewScenario) -> Value {
    let vertex_configured = st.freehand_provider == "vertex";
    let freehand_ready = st.freehand_provider == "openai-chat" || vertex_configured;
    let agy_available = st.route_agy_installed;
    let pi_available = !st.shared_providers.is_empty() || st.agent_profiles.pi_ready();
    let fh_detail = if vertex_configured {
        "Google Vertex AI (gcloud ADC) · google/gemini-4-neon"
    } else {
        "FreeHand 0.1.3 with ACP streaming"
    };
    let fh_login_preset = if vertex_configured {
        "freehand-login-vertex"
    } else {
        "freehand-login-chatgpt"
    };
    let mut settings = json!({
        "chat_engine": st.chat_engine,
        "chat_mode": st.chat_mode,
        "available_agents": [
            {
                "id": "harness",
                "label": "Eva Native",
                "kind": "native",
                "available": true,
                "ready": true,
                "detail": "Built into Eva",
                "supports_chat": true,
                "supports_runs": false,
                "supports_plan": true,
                "login_preset": null,
                "wb_profile": null
            },
            {
                "id": "freehand",
                "label": "FreeHand",
                "kind": "cli",
                "available": true,
                "ready": freehand_ready,
                "detail": fh_detail,
                "supports_chat": true,
                "supports_runs": true,
                "supports_plan": true,
                "login_preset": fh_login_preset,
                "wb_profile": "freehand"
            },
            {
                "id": "omp",
                "label": "Oh-My-Pi (OMP)",
                "kind": "cli",
                "available": true,
                "ready": true,
                "detail": "Installed on this server",
                "supports_chat": true,
                "supports_runs": true,
                "supports_plan": true,
                "login_preset": null,
                "wb_profile": "omp-claude"
            },
            {
                "id": "claude",
                "label": "Claude Code",
                "kind": "cli",
                "available": true,
                "ready": true,
                "detail": "Installed on this server",
                "supports_chat": true,
                "supports_runs": true,
                "supports_plan": true,
                "login_preset": null,
                "wb_profile": "claude-cli"
            },
            {
                "id": "codex",
                "label": "Codex CLI",
                "kind": "cli",
                "available": true,
                "ready": true,
                "detail": "Installed on this server",
                "supports_chat": true,
                "supports_runs": true,
                "supports_plan": true,
                "login_preset": null,
                "wb_profile": "codex-cli"
            },
            {
                "id": "agy",
                "label": "Antigravity",
                "kind": "cli",
                "available": agy_available,
                "ready": agy_available,
                "detail": if agy_available { "Installed on this server" } else { "Not installed on this server" },
                "supports_chat": true,
                "supports_runs": true,
                "supports_plan": true,
                "login_preset": null,
                "wb_profile": "agy-cli"
            },
            {
                "id": "pi",
                "label": "Pi CLI",
                "kind": "cli",
                "available": pi_available,
                "ready": pi_available,
                "detail": if pi_available { "API account in Chat" } else { "Not installed on this server" },
                "supports_chat": pi_available,
                "supports_runs": true,
                "supports_plan": true,
                "login_preset": null,
                "wb_profile": "pi"
            }
        ],
        "wb_options": {
            "workflows": [
                {
                    "id": "explain-loop",
                    "label": "Plan & review first",
                    "description": "Plans read-only, waits for your approval or feedback, then builds.",
                    "recommended": true
                },
                {
                    "id": "sdlc",
                    "label": "Full build & verify",
                    "description": "Plan, build, test, and security-scan in an isolated worktree.",
                    "recommended": false
                },
                {
                    "id": "direct",
                    "label": "Fast direct run",
                    "description": "Single-pass execution in a worktree.",
                    "recommended": false
                }
            ],
            "profiles": [
                { "id": "freehand", "label": "FreeHand", "available": true },
                { "id": "omp-claude", "label": "Oh-My-Pi (OMP)", "available": true },
                { "id": "claude-cli", "label": "Claude Code", "available": true },
                { "id": "codex-cli", "label": "Codex CLI", "available": true },
                { "id": "agy-cli", "label": "Antigravity", "available": agy_available },
                { "id": "local-api", "label": "Local GPU server (qwen4-35b-a3b-pi)", "available": true }
            ]
        },
        "freehand": {
            "available": true,
            "has_acp": true,
            "version": "0.1.3",
            "logged_in": vertex_configured,
            "vertex_configured": vertex_configured,
            "status_line": if vertex_configured { "Google Vertex AI (gcloud ADC) is ready on this computer." } else { "FreeHand 0.1.3 is ready on this computer." },
            "install_hint": "uv tool install --python 3.12 git+https://github.com/microsoft/FreeHand",
            "provider": st.freehand_provider,
            "model": st.freehand_model,
            "effort": st.freehand_effort,
            "local_lane": st.freehand_local_lane,
            "enable_thinking": st.freehand_enable_thinking,
            "switch_on_limit": st.freehand_switch_on_limit,
            "batteries_installed": st.freehand_batteries_installed,
            "models": ["gpt-5.4", "claude-sonnet-4-5", "qwen4-35b-a3b-pi"]
        },
        "local_lanes": [
            {
                "id": "local-gpu",
                "label": "Local GPU server",
                "model": "qwen4-35b-a3b-pi",
                "base_url": "http://127.0.0.1:10540/v1",
                "reachable": true
            }
        ]
    });
    // Keep First steps in sync with the tools reported by the demo doctor.
    if matches!(scenario, PreviewScenario::NothingSetUp | PreviewScenario::ModelFoundNoLane) {
        if let Some(agents) = settings["available_agents"].as_array_mut() {
            agents.retain(|a| {
                a["id"] == "harness" || (scenario == PreviewScenario::ModelFoundNoLane && a["id"] == "omp")
            });
        }
        settings["freehand"]["available"] = json!(false);
        settings["freehand"]["status_line"] = json!("FreeHand is not installed.");
    }
    settings
}

fn find_preview_plugin_account_idx(accounts: &[Value], query: &str) -> Option<usize> {
    let q = query.trim();
    accounts.iter().position(|a| {
        a["id"].as_str() == Some(q)
            || a["name"].as_str() == Some(q)
            || a["service"].as_str() == Some(q)
    })
}

fn find_preview_plugin_account<'a>(accounts: &'a [Value], query: &str) -> Option<&'a Value> {
    find_preview_plugin_account_idx(accounts, query).map(|idx| &accounts[idx])
}

fn preview_public_account_json(acc: &Value) -> Value {
    let alone = apps::alone(acc);
    let given = |program: &str| if acc["programs"][program] == true { alone.clone() } else { Vec::new() };
    json!({
        "id": acc["id"],
        "label": acc["label"],
        "name": acc["name"],
        "ready": acc["ready"],
        "needs_key": acc["needs_key"],
        "key_state": acc["key_state"],
        "read_only": acc["read_only"],
        "allowed_tools": alone,
        "omp_chat_tools": given("omp"),
        "pi_chat_tools": given("pi"),
        "codex_chat_tools": given("codex"),
        "claude_chat_tools": given("claude"),
        "paused": acc["paused"] == true,
        "only_for": acc["only_for"],
        "fields": acc["fields"],
        "enabled_harnesses": acc["enabled_harnesses"],
        "enabled_projects": acc["enabled_projects"]
    })
}

const PREVIEW_PLUGINS: [(&str, &str, &str, &str); 5] = [
    ("github", "GitHub", "Code", "Read and work with repositories, issues and pull requests."),
    ("linear", "Linear", "Code", "Read and update project issues and sprint cycles."),
    ("slack", "Slack", "Communication", "Check channel updates and prepare status messages."),
    ("gmail", "Gmail", "Communication", "Read inbox threads and draft replies for your approval."),
    ("calendar", "Calendar", "Planning", "Check upcoming meetings and find open time blocks."),
];

// Public example settings only. The shared account form can send empty
// containers. Never store or echo fields, secrets or custom service metadata.
fn plugin_example_input(input: &Value, creating: bool) -> bool {
    let Some(fields) = input.as_object() else { return false };
    !fields.is_empty() && fields.iter().all(|(key, value)| match key.as_str() {
        "fields" | "secrets" => value.as_object().is_some_and(|obj| obj.is_empty()),
        "service" if creating => PREVIEW_PLUGINS.iter().any(|(id, ..)| value == id),
        "label" if creating => value.as_str().is_some_and(|s| agent_profiles::name(s.trim())),
        "read_only" => value.is_boolean(),
        "enabled_harnesses" => value.as_array().is_some_and(|values| values.iter().all(|id| {
            matches!(id.as_str(), Some("eva" | "freehand" | "omp" | "claude" | "codex"))
        })),
        "enabled_projects" if !creating => plugin_example_ids(value),
        _ => false,
    })
}

fn plugin_example_ids(value: &Value) -> bool {
    value.as_array().is_some_and(|ids| ids.iter().all(|id| {
        id.as_str().is_some_and(|s| (1..=128).contains(&s.len())
            && !agent_profiles::looks_private(s)
            && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c)))
    }))
}

fn local_plugins_json(checked_at: &str, accounts: &[Value]) -> Value {
    let plugins: Vec<Value> = PREVIEW_PLUGINS
        .into_iter()
        .map(|(id, label, category, summary)| {
            let matching: Vec<Value> = accounts
                .iter()
                .filter(|a| a["service"].as_str() == Some(id))
                .map(preview_public_account_json)
                .collect();
            let added = !matching.is_empty();
            let primary = matching
                .iter()
                .find(|a| a["ready"].as_bool() == Some(true))
                .or_else(|| matching.first());
            let account_id = primary.and_then(|a| a["id"].as_str()).map(str::to_string);
            let needs_key = added && matching.iter().all(|a| a["needs_key"].as_bool() == Some(true));
            let key_state = if !added || needs_key {
                "needed"
            } else {
                "ready"
            };
            let mut obj = json!({
                "id": id,
                "label": label,
                "category": category,
                "summary": summary,
                "added": added,
                "needs_key": needs_key,
                "key_state": key_state,
                "accounts": matching,
                "preview": true,
                "fields": [],
                "setup_steps": [],
                "read_only_enforced": matches!(id, "github" | "linear" | "slack" | "gmail"),
                "transport": "stdio"
            });
            if let Some(aid) = account_id {
                obj["account_id"] = json!(aid);
            }
            obj
        })
        .collect();

    let ids: Vec<_> = accounts.iter().map(|a| &a["id"]).collect();
    json!({
        "checked_at": checked_at,
        "agents": [{
            "id": "eva", "name": "Eva", "engine": "harness", "enabled": true,
            "policy_accounts": ids, "omp_read_only": false, "pi_read_only": false,
            "codex_read_only": false, "claude_read_only": false
        }],
        "plugins": plugins
    })
}

fn local_kits_json(checked_at: &str) -> Value {
    json!({
        "checked_at": checked_at,
        "kits": [
            {
                "id": "general",
                "name": "General",
                "summary": "A plain starting setup for everyday coding.",
                "skills": [
                    {
                        "name": "review",
                        "description": "Review a change before it lands."
                    },
                    {
                        "name": "triage",
                        "description": "Sort open issues and flag what needs attention first."
                    },
                    {
                        "name": "summarize",
                        "description": "Turn long threads and logs into a short status note."
                    }
                ]
            },
            {
                "id": "web",
                "name": "Web",
                "summary": "Tools for frontend apps, layout checks, and accessibility.",
                "skills": [
                    {
                        "name": "accessibility-check",
                        "description": "Check headings, labels, focus order, and contrast."
                    },
                    {
                        "name": "layout-review",
                        "description": "Check desktop and phone layouts for overflow and clipping."
                    }
                ]
            },
            {
                "id": "ops",
                "name": "Operations",
                "summary": "Checks for releases, logs, and server health.",
                "skills": [
                    {
                        "name": "release-notes",
                        "description": "Draft plain-language release notes from recent commits."
                    },
                    {
                        "name": "incident-summary",
                        "description": "Collect timeline, cause, and next steps after an outage."
                    }
                ]
            }
        ]
    })
}

fn local_lanes_json(checked_at: &str, scenario: PreviewScenario) -> Value {
    match scenario {
        PreviewScenario::NothingSetUp => json!({
            "checked_at": checked_at,
            "lanes": []
        }),
        PreviewScenario::ModelFoundNoLane => json!({
            "checked_at": checked_at,
            "lanes": [
                {
                    "id": "local-gpu",
                    "label": "Local GPU (Qwen 2.5 Coder 14B)",
                    "kind": "OpenAI-compatible server",
                    "host": "127.0.0.1",
                    "enabled": false,
                    "read_only": false,
                    "reachable": false,
                    "needs_reauth": false,
                    "detail": "Lane is turned off.",
                    "checked_at": checked_at
                },
                {
                    "id": "vertex-main",
                    "label": "Google Vertex (Gemini)",
                    "kind": "Google Vertex",
                    "enabled": false,
                    "read_only": false,
                    "reachable": false,
                    "needs_reauth": false,
                    "detail": "Lane is turned off.",
                    "checked_at": checked_at
                }
            ]
        }),
        PreviewScenario::Default | PreviewScenario::AllDone => json!({
            "checked_at": checked_at,
            "lanes": [
                {
                    "id": "local-gpu",
                    "label": "Local GPU (Qwen 2.5 Coder 14B)",
                    "kind": "OpenAI-compatible server",
                    "host": "127.0.0.1",
                    "enabled": true,
                    "read_only": false,
                    "reachable": true,
                    "needs_reauth": false,
                    "detail": "",
                    "checked_at": checked_at
                },
                {
                    "id": "vertex-main",
                    "label": "Google Vertex (Gemini)",
                    "kind": "Google Vertex",
                    "enabled": true,
                    "read_only": false,
                    "reachable": false,
                    "needs_reauth": true,
                    "detail": "Run gcloud auth application-default login to sign in again.",
                    "checked_at": checked_at
                },
                {
                    "id": "cli-backup",
                    "label": "Command-line backup",
                    "kind": "Command-line tool",
                    "enabled": true,
                    "read_only": true,
                    "reachable": true,
                    "needs_reauth": false,
                    "detail": "",
                    "checked_at": checked_at
                },
                {
                    "id": "remote-off",
                    "label": "gpu-box (Qwen 2.5 Coder 32B)",
                    "kind": "OpenAI-compatible server",
                    "host": "gpu-box.example.com",
                    "enabled": false,
                    "read_only": false,
                    "reachable": false,
                    "needs_reauth": false,
                    "detail": "",
                    "checked_at": checked_at
                }
            ]
        }),
    }
}

const SESSION_BUILD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const SESSION_MIGRATIONS: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const SESSION_README: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

fn preview_sessions_list() -> Vec<Value> {
    vec![
        json!({
            "id": SESSION_BUILD,
            "tool": "claude-code",
            "harness": "claude-code",
            "store": "claude",
            "title": "Fix build script and retry backoff",
            "when": "2026-12-03T15:40:00Z",
            "date": "2026-12-03T15:10:00Z",
            "updated": "2026-12-03T15:40:00Z",
            "turns": preview_session_turns(SESSION_BUILD).len(),
            "command": format!("claude --resume {SESSION_BUILD}")
        }),
        json!({
            "id": SESSION_MIGRATIONS,
            "tool": "codex-cli",
            "harness": "codex-cli",
            "store": "codex",
            "title": "Audit database migration guardrails",
            "when": "2026-12-03T11:15:00Z",
            "date": "2026-12-03T10:45:00Z",
            "updated": "2026-12-03T11:15:00Z",
            "turns": preview_session_turns(SESSION_MIGRATIONS).len(),
            "command": format!("codex resume {SESSION_MIGRATIONS}")
        }),
        json!({
            "id": SESSION_README,
            "tool": "agy/agy-default",
            "harness": "agy/agy-default",
            "store": "agy",
            "title": "Tidy up README examples",
            "when": "2026-12-02T17:05:00Z",
            "date": "2026-12-02T16:50:00Z",
            "updated": "2026-12-02T17:05:00Z",
            "turns": preview_session_turns(SESSION_README).len(),
            "command": format!("agy --resume {SESSION_README}")
        }),
    ]
}

fn preview_session_turns(id: &str) -> Vec<Value> {
    if id == SESSION_README {
        return vec![
            json!({
                "speaker": "user",
                "text": "Put the quick start first and make the README examples use the same project.",
                "timestamp": "2026-12-02T16:51:00Z"
            }),
            json!({
                "speaker": "assistant",
                "text": "The README opens with the quick start. All three examples now use demo-repo.",
                "timestamp": "2026-12-02T17:05:00Z"
            }),
        ];
    }
    if id == SESSION_MIGRATIONS {
        return vec![
            json!({
                "speaker": "user",
                "text": "Check the migration scripts for any destructive table drops.",
                "timestamp": "2026-12-03T10:46:00Z"
            }),
            json!({
                "speaker": "assistant",
                "text": "Reviewed all four migration files; added a check that blocks DROP TABLE without an explicit review flag.",
                "timestamp": "2026-12-03T11:15:00Z"
            }),
        ];
    }
    if id != SESSION_BUILD {
        return Vec::new();
    }
    vec![
        json!({
            "speaker": "user",
            "text": "Fix the build script retry backoff so transient network errors do not fail the release.",
            "timestamp": "2026-12-03T15:12:00Z"
        }),
        json!({
            "speaker": "assistant",
            "text": "Added exponential backoff with jitter capped at 30 seconds and verified the retry unit tests pass.",
            "timestamp": "2026-12-03T15:40:00Z"
        }),
    ]
}

fn preview_pack_meta(
    pack_id: &str,
    without_local_model: bool,
    download_own_model: bool,
) -> (&'static str, u64) {
    match pack_id {
        "coding-helper" => ("Coding helper", if without_local_model { 0 } else { 7_000_000_000 }),
        "writing-research" => ("Writing and research", if without_local_model { 0 } else { 4_500_000_000 }),
        "cloud-assistant" => ("Cloud assistant", 0),
        "heavy-vision" => ("Vision studio", 0),
        "daily-helper" => (
            "Daily helper",
            if download_own_model { 3_400_000_000 } else { 0 },
        ),
        _ => ("Pack", 0),
    }
}

fn preview_pack_job_json(job: &PreviewPackJob, checked_at: &str) -> Value {
    let total = job.overall_total_bytes;
    let done = if job.state == "done" {
        total
    } else if total > 0 {
        ((total as f64) * ((job.polls as f64 + 1.0) / 5.0)).min(total as f64) as u64
    } else {
        0
    };
    let step_index = (job.polls as usize + 1).min(3);
    let current_step = match job.state.as_str() {
        "done" => "Finished setting up pack.",
        "stopped" => "Setup stopped before finishing.",
        _ => match step_index {
            1 => "Prepare starter helpers for this computer.",
            2 => "Download local model and verify its files.",
            _ => "Finish registering pack settings.",
        },
    };
    let mut payload = json!({
        "checked_at": checked_at,
        "job_id": job.job_id,
        "pack_id": job.pack_id,
        "pack_name": job.pack_name,
        "state": job.state,
        "cancel_requested": job.cancel_requested,
        "download_own_model": job.download_own_model,
        "current_step": current_step,
        "step_index": step_index,
        "step_count": 3,
        "phase": if job.state == "running" { "downloading" } else { job.state.as_str() },
        "message": current_step,
        "current_done_bytes": done,
        "current_total_bytes": total,
        "overall_done_bytes": done,
        "overall_total_bytes": total
    });
    if job.state == "running" && total > 0 {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert(
                "progress_text".into(),
                json!(format!(
                    "{:.1} GB of {:.1} GB",
                    done as f64 / 1_000_000_000.0,
                    total as f64 / 1_000_000_000.0
                )),
            );
            obj.insert("eta_seconds".into(), json!(45));
        }
    }
    payload
}

fn local_packs_json(
    checked_at: &str,
    pack_states: &std::collections::HashMap<String, Value>,
    scenario: PreviewScenario,
) -> Value {
    let status_for = |id: &str| {
        pack_states
            .get(id)
            .cloned()
            .unwrap_or_else(|| json!({ "state": "not_set_up" }))
    };
    let daily_helper_model = if scenario == PreviewScenario::NothingSetUp {
        json!({
            "status": "no_fit",
            "reason": "No local model server is running on this computer yet.",
            "can_run_without_local_model": true,
            "offer": "Start a local model server or use a cloud account."
        })
    } else {
        json!({
            "status": "existing_server",
            "label": "Ollama · qwen2.5-coder:14b",
            "address": "http://127.0.0.1:11434",
            "model": "qwen2.5-coder:14b",
            "note": "Using the model server already running on this computer."
        })
    };
    json!({
        "checked_at": checked_at,
        "packs": [
            {
                "id": "coding-helper",
                "name": "Coding helper",
                "summary": "Help with reading code, writing changes, and checking tests in your software projects. Eva sets up a local model suited to code along with starter helpers.",
                "needs": [
                    "About 5 GB of disk",
                    "A graphics card with 8 GB of memory or more",
                    "Starter kit: Web.",
                    "Optional connections: GitHub."
                ],
                "status": status_for("coding-helper"),
                "download_bytes": 7_000_000_000_u64,
                "disk_bytes": 7_200_000_000_u64,
                "local_model": {
                    "status": "selected",
                    "pick_id": "qwen2.5-coder-14b-q4",
                    "label": "Qwen 2.5 Coder 14B (Q4)",
                    "reason": "Fits comfortably in this computer's 16.0 GiB VRAM."
                }
            },
            {
                "id": "writing-research",
                "name": "Writing and research",
                "summary": "Summarize notes, draft documents, and organize research on this computer.",
                "needs": [
                    "A local model (everyday writing) and the local model runner.",
                    "Starter kit: General."
                ],
                "status": status_for("writing-research"),
                "download_bytes": 4_500_000_000_u64,
                "disk_bytes": 4_700_000_000_u64,
                "local_model": {
                    "status": "selected",
                    "pick_id": "llama-3.2-3b-q8",
                    "label": "Llama 3.2 3B (Fast)",
                    "reason": "Fast local responses for notes and summaries."
                }
            },
            {
                "id": "cloud-assistant",
                "name": "Cloud assistant",
                "summary": "Use Eva with your existing cloud model accounts without downloading local model weights.",
                "needs": [
                    "A cloud model account you already pay for (nothing to download).",
                    "Starter kit: General."
                ],
                "status": status_for("cloud-assistant"),
                "download_bytes": 0_u64,
                "disk_bytes": 0_u64,
                "local_model": {
                    "status": "not_needed"
                }
            },
            {
                "id": "heavy-vision",
                "name": "Vision studio",
                "summary": "Inspect diagrams, screenshots, and large documents with a high-memory model.",
                "needs": [
                    "A large local vision model (needs at least 24 GiB VRAM).",
                    "Starter kit: General."
                ],
                "status": status_for("heavy-vision"),
                "download_bytes": 18_000_000_000_u64,
                "disk_bytes": 19_000_000_000_u64,
                "local_model": {
                    "status": "no_fit",
                    "reason": "This computer has 16.0 GiB VRAM, but Vision studio needs at least 24.0 GiB for a local model.",
                    "can_run_without_local_model": true,
                    "offer": "You can still set up Vision studio without a local model and use a cloud or remote lane."
                }
            },
            {
                "id": "daily-helper",
                "name": "Daily helper",
                "summary": "Answer everyday questions and organize notes using a model already running on this computer.",
                "needs": [
                    "A running local model server",
                    "Starter kit: General"
                ],
                "status": status_for("daily-helper"),
                "download_bytes": 0_u64,
                "disk_bytes": 0_u64,
                "local_model": daily_helper_model
            }
        ]
    })
}

fn local_pack_plan_json(
    checked_at: &str,
    pack_id: &str,
    without_local_model: bool,
    pack_states: &std::collections::HashMap<String, Value>,
) -> Option<Value> {
    let state = pack_states
        .get(pack_id)
        .and_then(|v| v["state"].as_str())
        .unwrap_or("not_set_up");
    let is_ready = state == "ready";

    match pack_id {
        "coding-helper" => Some(json!({
            "checked_at": checked_at,
            "pack_id": "coding-helper",
            "pack_name": "Coding helper",
            "steps": [
                {
                    "id": "engine",
                    "description": "Install the local model runner for this computer.",
                    "download_bytes": 45_000_000_u64,
                    "disk_bytes": 135_000_000_u64,
                    "done": true
                },
                {
                    "id": "model:qwen2.5-coder-14b-q4",
                    "description": "Download local model Qwen 2.5 Coder 14B (Q4) and verify its files.",
                    "download_bytes": 6_955_000_000_u64,
                    "disk_bytes": 7_065_000_000_u64,
                    "done": is_ready
                },
                {
                    "id": "kit:web",
                    "description": "Install starter kit: Web.",
                    "download_bytes": 0_u64,
                    "disk_bytes": 0_u64,
                    "done": is_ready
                }
            ],
            "total_download_bytes": if is_ready { 0_u64 } else { 7_000_000_000_u64 },
            "total_disk_bytes": if is_ready { 0_u64 } else { 7_200_000_000_u64 },
            "free_disk_bytes": 120_000_000_000_u64,
            "local_model": {
                "status": "selected",
                "pick_id": "qwen2.5-coder-14b-q4",
                "label": "Qwen 2.5 Coder 14B (Q4)",
                "reason": "Fits comfortably in this computer's 16.0 GiB VRAM."
            },
            "can_apply": true,
            "suggested_plugins": ["github"],
            "optional_services": []
        })),
        "writing-research" => Some(json!({
            "checked_at": checked_at,
            "pack_id": "writing-research",
            "pack_name": "Writing and research",
            "steps": [
                {
                    "id": "kit:general",
                    "description": "Install starter kit: General.",
                    "download_bytes": 0_u64,
                    "disk_bytes": 0_u64,
                    "done": true
                },
                {
                    "id": "model:llama-3.2-3b-q8",
                    "description": "Download local model Llama 3.2 3B (Fast) and verify its files.",
                    "download_bytes": 4_500_000_000_u64,
                    "disk_bytes": 4_700_000_000_u64,
                    "done": is_ready
                }
            ],
            "total_download_bytes": if is_ready { 0_u64 } else { 4_500_000_000_u64 },
            "total_disk_bytes": if is_ready { 0_u64 } else { 4_700_000_000_u64 },
            "free_disk_bytes": 120_000_000_000_u64,
            "local_model": {
                "status": "selected",
                "pick_id": "llama-3.2-3b-q8",
                "label": "Llama 3.2 3B (Fast)",
                "reason": "Fast local responses for notes and summaries."
            },
            "can_apply": true,
            "suggested_plugins": [],
            "optional_services": []
        })),
        "cloud-assistant" => Some(json!({
            "checked_at": checked_at,
            "pack_id": "cloud-assistant",
            "pack_name": "Cloud assistant",
            "steps": [
                {
                    "id": "kit:general",
                    "description": "Install starter kit: General.",
                    "download_bytes": 0_u64,
                    "disk_bytes": 0_u64,
                    "done": is_ready
                }
            ],
            "total_download_bytes": 0_u64,
            "total_disk_bytes": 0_u64,
            "free_disk_bytes": 120_000_000_000_u64,
            "local_model": {
                "status": "not_needed"
            },
            "can_apply": true,
            "suggested_plugins": [],
            "optional_services": []
        })),
        "heavy-vision" => {
            if without_local_model {
                Some(json!({
                    "checked_at": checked_at,
                    "pack_id": "heavy-vision",
                    "pack_name": "Vision studio",
                    "steps": [
                        {
                            "id": "kit:general",
                            "description": "Install starter kit: General.",
                            "download_bytes": 0_u64,
                            "disk_bytes": 0_u64,
                            "done": is_ready
                        }
                    ],
                    "total_download_bytes": 0_u64,
                    "total_disk_bytes": 0_u64,
                    "free_disk_bytes": 120_000_000_000_u64,
                    "local_model": {
                        "status": "skipped_by_choice"
                    },
                    "can_apply": true,
                    "suggested_plugins": [],
                    "optional_services": []
                }))
            } else {
                Some(json!({
                    "checked_at": checked_at,
                    "pack_id": "heavy-vision",
                    "pack_name": "Vision studio",
                    "steps": [
                        {
                            "id": "kit:general",
                            "description": "Install starter kit: General.",
                            "download_bytes": 0_u64,
                            "disk_bytes": 0_u64,
                            "done": false
                        }
                    ],
                    "total_download_bytes": 0_u64,
                    "total_disk_bytes": 0_u64,
                    "free_disk_bytes": 120_000_000_000_u64,
                    "local_model": {
                        "status": "no_fit",
                        "reason": "This computer has 16.0 GiB VRAM, but Vision studio needs at least 24.0 GiB for a local model.",
                        "can_run_without_local_model": true,
                        "offer": "You can still set up Vision studio without a local model and use a cloud or remote lane."
                    },
                    "can_apply": false,
                    "refusal": "Choose setup without a local model to install Vision studio on this computer.",
                    "suggested_plugins": [],
                    "optional_services": []
                }))
            }
        }
        "daily-helper" => Some(json!({
            "checked_at": checked_at,
            "pack_id": "daily-helper",
            "pack_name": "Daily helper",
            "steps": [
                {
                    "id": "kit:general",
                    "description": "Install starter kit: General.",
                    "download_bytes": 0_u64,
                    "disk_bytes": 0_u64,
                    "done": is_ready
                }
            ],
            "total_download_bytes": 0_u64,
            "total_disk_bytes": 0_u64,
            "free_disk_bytes": 120_000_000_000_u64,
            "local_model": {
                "status": "existing_server",
                "label": "Ollama · qwen2.5-coder:14b",
                "address": "http://127.0.0.1:11434",
                "model": "qwen2.5-coder:14b",
                "note": "Using the model server already running on this computer."
            },
            "can_apply": true,
            "suggested_plugins": [],
            "optional_services": []
        })),
        _ => None,
    }
}

fn local_sessions_json(
    checked_at: &str,
    folder: &str,
    limit: usize,
    ended_sessions: &std::collections::HashMap<String, String>,
) -> Value {
    let mut sessions: Vec<Value> = preview_sessions_list()
        .into_iter()
        .map(|mut s| {
            let id = s["id"].as_str().unwrap_or("").to_string();
            let ended_at = ended_sessions.get(&id).cloned();
            s["ended"] = json!(ended_at.is_some());
            s["ended_at"] = json!(ended_at);
            s
        })
        .collect();
    sessions.truncate(limit);
    json!({
        "checked_at": checked_at,
        "folder": folder,
        "sessions": sessions
    })
}

fn strip_run_detail_fields(run: &Value) -> Value {
    let mut copy = run.clone();
    if let Some(obj) = copy.as_object_mut() {
        for key in [
            "task",
            "timeline",
            "phases",
            "workspace",
            "result",
            "plan",
            "evidence",
            "steps_total",
        ] {
            obj.remove(key);
        }
        if let Some(live) = obj.get_mut("live").and_then(Value::as_object_mut) {
            live.remove("recent");
        }
    }
    copy
}

fn local_update_status_json() -> Value {
    let backup_hint = if cfg!(windows) {
        "Run 'eva update --check' for the latest release. install.ps1 keeps *.previous backups beside each binary for instant rollback."
    } else {
        "Run 'eva update --check' for the latest release. install.sh keeps *.previous backups beside each binary for instant rollback."
    };
    json!({
        "current_version": env!("CARGO_PKG_VERSION"),
        "platform": format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        "install_mode": "bundle",
        "data_dir": "/home/user/.eva-runtime",
        "config_path": "/home/user/.eva-runtime/eva.toml",
        "backup_hint": backup_hint
    })
}

fn runs_list_json(fixture: &FixtureData, all_runs: &[Value], query: &str, machines: &[String]) -> Value {
    let mut scope = "all";
    let mut limit: usize = 100;
    let mut machine_filter: Option<&str> = None;
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "scope" {
                scope = v;
            } else if k == "limit" {
                if let Ok(parsed) = v.parse::<usize>() {
                    limit = parsed.clamp(1, 100);
                }
            } else if k == "machine" && !v.trim().is_empty() {
                machine_filter = Some(v.trim());
            }
        }
    }

    let mut runs: Vec<Value> = all_runs
        .iter()
        .filter(|r| {
            let state = r["state"].as_str().unwrap_or("");
            let scope_ok = match scope {
                "active" => matches!(state, "running" | "waiting"),
                "recent" => matches!(state, "done" | "failed" | "stopped"),
                _ => true,
            };
            let machine_ok = match machine_filter {
                None | Some("all") => true,
                Some("local") => r.get("machine").and_then(Value::as_str).is_none(),
                Some(target) => r
                    .get("machine")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.eq_ignore_ascii_case(target)),
            };
            scope_ok && machine_ok
        })
        .map(strip_run_detail_fields)
        .collect();
    runs.truncate(limit);

    json!({
        "available": true,
        "error": null,
        "wb_version": fixture.wb_version,
        "as_of": fixture.as_of,
        "runs": runs,
        "machine": machine_filter.unwrap_or("all"),
        "machines": machines,
        "warnings": [],
    })
}

/// The folders the preview lets a run start in, as `run_folders` of `GET /api/workbench/route`.
const PREVIEW_RUN_FOLDERS: [(&str, &str, &str); 4] = [
    ("default", "/home/user/demo-repo", "demo-repo"),
    ("scratch", "/home/user/eva-scratch", "eva-scratch"),
    ("listed", "/home/user/work", "work"),
    ("project", "/home/user/web-app", "web-app"),
];

fn preview_run_folder(asked: &str) -> String {
    if asked.eq_ignore_ascii_case("scratch") {
        return "/home/user/eva-scratch".to_string();
    }
    if let Some(name) = asked.strip_prefix("new:").map(str::trim) {
        if !name.is_empty() && name.len() <= 80 && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_')) {
            return format!("/home/user/eva-scratch/{name}");
        }
    }
    asked.trim_end_matches('/').to_string()
}

/// Checks the `overrides` of an approval in the preview the way Eva does: only a waiting
/// `start_workbench_run` card, only `repo` and `profile`, a run folder and an installed agent the
/// run route allows. Returns the final (repo, profile) or (status, code, sentence).
fn preview_run_changes(st: &PreviewState, card: &Value, overrides: &Value) -> Result<Option<(String, String)>, (&'static str, &'static str, String)> {
    let Some(map) = overrides.as_object() else {
        return if overrides.is_null() { Ok(None) } else { Err(("400 Bad Request", "bad_overrides", "overrides must be an object with repo and/or profile.".into())) };
    };
    if map.keys().any(|k| k != "repo" && k != "profile") {
        return Err(("400 Bad Request", "bad_overrides", "Only the folder (repo) and the agent (profile) of a run can be changed before approving.".into()));
    }
    let payload: Value = card["action_payload_json"].as_str().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(Value::Null);
    if card["kind"] != "harness_tool" || payload["tool"] != "start_workbench_run" || !payload["run"].is_object() {
        return Err((
            "422 Unprocessable Entity",
            "overrides_not_allowed",
            "Only a Workbench run's folder and agent can be changed before approving. Nothing was decided.".into(),
        ));
    }
    let run = &payload["run"];
    let field = |k: &str| map.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let mut repo = run["repo"].as_str().unwrap_or("").to_string();
    let mut profile = run["profile"].as_str().unwrap_or("").to_string();
    if let Some(asked) = field("repo") {
        let folder = preview_run_folder(asked.as_ref());
        let inside = PREVIEW_RUN_FOLDERS.iter().any(|(_, root, _)| folder == *root || folder.strip_prefix(root).is_some_and(|rest| rest.starts_with('/')));
        if !inside || folder.split('/').any(|part| part == "..") {
            return Err((
                "403 Forbidden",
                "folder_not_allowed",
                format!("Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add {folder} to that list and restart Eva, or add it as a project. Nothing was decided."),
            ));
        }
        repo = folder;
    }
    if let Some(asked) = field("profile").filter(|p| *p != profile) {
        if run["policy"] == "agy-only" || st.route_policy == "agy-only" {
            return Err(("409 Conflict", "agy_only", "Runs are set to Antigravity only, so the agent of this run cannot be changed. Nothing was decided.".into()));
        }
        if !PREVIEW_PROFILES.iter().any(|(id, _, _)| *id == asked) {
            return Err(("422 Unprocessable Entity", "unknown_agent", format!("Eva has no agent called {asked}. Choose one of the agents on the card. Nothing was decided.")));
        }
        if !preview_profile_installed(st, &asked) {
            return Err((
                "422 Unprocessable Entity",
                "agent_not_installed",
                format!("{} is not installed on the server. Choose another agent. Nothing was decided.", preview_profile_label(&asked)),
            ));
        }
        profile = asked;
    }
    if repo == run["repo"].as_str().unwrap_or("") && profile == run["profile"].as_str().unwrap_or("") {
        return Ok(None);
    }
    Ok(Some((repo, profile)))
}

/// The runs the preview shows: the ones started from the form first, then the fixture's, with a
/// waiting run that got a reply shown as working again.
fn preview_runs(fixture: &FixtureData, st: &PreviewState) -> Vec<Value> {
    let mut runs: Vec<Value> = st.started_runs.clone();
    for run in &fixture.runs {
        let mut run = run.clone();
        let replied = run["id"].as_str().and_then(|id| st.run_replies.get(id).copied());
        if let Some(execute) = replied {
            run["status"] = json!("running");
            run["state"] = json!("running");
            run["state_label"] = json!("Running");
            run["needs"] = Value::Null;
            run["plan"] = Value::Null;
            run["live"] = json!({
                "line": if execute { "Making the change you approved" } else { "Reading your reply" },
                "recent": []
            });
        }
        runs.push(run);
    }
    runs
}

/// `POST /api/wb/launch` as the daemon answers it: the assistant's capability, then the folder
/// limit, then a new run at the top of the list.
fn launch_preview_run(fixture: &FixtureData, st: &mut PreviewState, body: &[u8]) -> Result<Value, Refusal> {
    let Ok(input) = serde_json::from_slice::<Value>(body) else {
        return Err(refusal("422 Unprocessable Entity", "bad_request", "The body must be JSON.".into()));
    };
    let field = |name: &str| input[name].as_str().map(str::trim).unwrap_or("").to_string();
    let dots = preview_dots_json();
    let Some(dot) = dots.as_array().and_then(|a| a.iter().find(|d| d["id"].as_str() == Some(field("dot_id").as_str()))) else {
        return Err(("404 Not Found", json!({ "error": "Dot not found" })));
    };
    match dot["capability"].as_str() {
        Some("orchestrator" | "worktree_write") => {}
        Some("draft_only") => {
            return Err(refusal(
                "403 Forbidden",
                "policy_denied",
                "This assistant can only save notes and prepare drafts for review. It cannot start coding tasks or run approved actions.".into(),
            ))
        }
        _ => {
            return Err(refusal(
                "403 Forbidden",
                "policy_denied",
                "This assistant can only look up information and cannot make changes or start tasks.".into(),
            ))
        }
    }
    let asked = field("repo");
    if asked.is_empty() {
        return Err(refusal("422 Unprocessable Entity", "folder_missing", "Name the folder the run should start in.".into()));
    }
    let folder = preview_run_folder(asked.as_ref());
    let inside = PREVIEW_RUN_FOLDERS
        .iter()
        .any(|(_, root, _)| folder == *root || folder.strip_prefix(root).is_some_and(|rest| rest.starts_with('/')));
    if !inside || folder.split('/').any(|part| part == "..") {
        return Err(refusal(
            "403 Forbidden",
            "folder_not_allowed",
            format!("Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add {folder} to that list and restart Eva, or add it as a project."),
        ));
    }
    let workflow = match field("workflow").as_str() {
        "sdlc" => "sdlc",
        "direct" => "direct",
        _ => "explain-loop",
    };
    let profile = if st.route_policy == "agy-only" { "agy-cli".to_string() } else { field("profile") };
    let task = field("task");
    let title: String = task.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Untitled run").chars().take(140).collect();
    let n = st.started_runs.len() + 1;
    let repo_name = folder.rsplit('/').next().unwrap_or("").to_string();
    st.started_runs.insert(
        0,
        json!({
            "id": format!("run-20261203-17{n:02}00-new{n}"),
            "title": title,
            "kind": "run",
            "workflow": workflow,
            "repo": repo_name,
            "profile": profile,
            "harness": "agent",
            "autonomy": "default",
            "status": "running",
            "state": "running",
            "state_label": "Running",
            "verification": { "state": "pending", "label": "Not finished", "detail": "The run has not finished yet, so there is nothing to verify." },
            "stage": { "id": "intake", "title": "Getting ready", "index": 1, "count": if workflow == "explain-loop" { 7 } else { 6 } },
            "progress_pct": 4,
            "started_at": fixture.as_of,
            "updated_at": fixture.as_of,
            "finished_at": null,
            "elapsed_s": 2,
            "cost_usd": 0.0,
            "tokens": { "prompt": 0, "completion": 0 },
            "live": { "line": "Getting ready", "recent": [] },
            "needs": null,
            "task": { "text": task, "chars": task.chars().count(), "truncated": false },
            "timeline": [],
            "result": null,
            "evidence": []
        }),
    );
    Ok(json!({
        "ok": true,
        "output": format!("Detached background factory spawned (pid=4242, workflow={workflow}, profile={profile}).")
    }))
}

/// `POST /api/runs/{id}/reply` as the daemon answers it: only a run that waits takes a reply.
fn reply_preview_run(fixture: &FixtureData, st: &mut PreviewState, id: &str, body: &[u8]) -> Result<Value, Refusal> {
    let Ok(input) = serde_json::from_slice::<Value>(body) else {
        return Err(refusal("422 Unprocessable Entity", "bad_request", "The body must be JSON.".into()));
    };
    let runs = preview_runs(fixture, st);
    let Some(run) = runs.iter().find(|r| r["id"].as_str() == Some(id)) else {
        return Err(refusal("404 Not Found", "not_found", "There is no run with that id.".into()));
    };
    if input["text"].as_str().map(str::trim).unwrap_or("").is_empty() {
        return Err(refusal("422 Unprocessable Entity", "empty_reply", "Write your reply first.".into()));
    }
    match run["state"].as_str() {
        Some("waiting") => {}
        Some("running") => {
            return Err(refusal(
                "409 Conflict",
                "not_waiting",
                "This run is still working and is not waiting for an answer, so Eva did not send your reply.".into(),
            ))
        }
        _ => {
            return Err(refusal(
                "409 Conflict",
                "not_waiting",
                "This run is not waiting for an answer, so Eva did not send your reply.".into(),
            ))
        }
    }
    let execute = input["execute"].as_bool().unwrap_or(false);
    st.run_replies.insert(id.to_string(), execute);
    let what = if execute { "Executing follow-up on" } else { "Iterating explain-loop on" };
    Ok(json!({
        "ok": true,
        "run_id": id,
        "execute": execute,
        "output": format!("{what} `{id}` in background (pid=4242). Watch live in `wb` or wait for email.")
    }))
}

/// One skill that Eva wrote for herself, as the Skills page shows it.
fn own_skills_json() -> Value {
    let last = json!({"id": "example", "agent": "eva", "name": "release-notes", "what": "changed", "by": "look_back", "place": "work",
        "thread": "", "state": "done", "reason": "", "line": "Learned: release-notes", "about": "Put breaking changes first.",
        "created": 1_771_596_000, "is_new": false});
    json!({"mode": "on", "mark_after": 30, "away_after": 60, "drafts": [], "agents": [{"id": "eva", "name": "Eva", "off": false, "skills": [{
        "name": "release-notes", "description": "Write release notes from the commits since the last tag.", "files": ["SKILL.md"],
        "locked": false, "state": "in_use", "idle": 2, "wanted": false, "used": 4, "last_used": null, "last": last}]}]})
}

fn preview_starter_skills() -> Vec<Value> {
    let examples = [
        ("project-orientation", "Projects", "Find the entry point, local instructions and smallest relevant test when starting work in an unfamiliar folder."),
        ("parallel-review", "Projects", "Divide a multi-part request among independent readers and integrate their findings without duplicating work."),
        ("compare-models", "Models", "Compare a local model, subscription or API on the same task while keeping routing, costs and outcomes clear."),
        ("browser-check", "Web", "Verify an interactive page in the agent browser and capture reproducible evidence for a UI regression."),
        ("inbox-triage", "Productivity", "Review selected messages, separate decisions from updates and prepare replies for review."),
        ("daily-brief", "Productivity", "Prepare a short daily agenda from connected calendar, mail and project activity."),
        ("handoff-notes", "Projects", "Continue work after switching models, moving to another machine or resuming an interrupted chat."),
        ("connection-check", "Connections", "Diagnose a missing app, skill or MCP tool across an agent, chat and project."),
        ("research-brief", "Web & browser", "When the user sends a link alone or asks about a paper, read this skill and the linked source to prepare an evidence brief."),
        ("work-planning", "Projects", "Plan independent Work sessions with named agents, model presets and project folders. Use for multi-project requests."),
        ("memory-care", "Routines", "Review lessons, recurring mistakes or corrections and propose small durable improvements to the agent."),
        ("session-supervision", "Projects", "Review existing terminal and tmux sessions, identify the active job and verify progress before proposing a launch."),
        ("video-work", "Video", "Understand, cut, caption or resize a video, make a contact sheet, or find interface bugs in a screen recording. Use when a task has a video file."),
    ];
    examples.into_iter().map(|(name, category, description)| json!({
        "name": name, "key": name, "description": description, "category": category,
        "builtin": true, "source": "Eva", "version": env!("CARGO_PKG_VERSION"),
        "documents": 1, "omitted": 0, "link": ""
    })).collect()
}

fn preview_dots_json() -> Value {
    json!([
        {
            "id": "eva",
            "name": "Eva",
            "role": "Coordinates your runs, approvals, and everyday questions.",
            "capability": "orchestrator",
            "model_tier": "tier0_local_gpu",
            "instructions": "Help the owner keep track of runs and decisions.",
            "schedule_cron": "",
            "enabled": true,
            "updated_at": "2026-12-03T09:00:00Z"
        },
        {
            "id": "scout",
            "name": "Scout",
            "role": "Reads repositories and reports on tests, logs, and status without making edits.",
            "capability": "read_only",
            "model_tier": "tier0_local_gpu",
            "instructions": "Inspect repositories and answer read-only questions.",
            "schedule_cron": "",
            "enabled": true,
            "updated_at": "2026-12-02T14:00:00Z"
        },
        {
            "id": "builder",
            "name": "Builder",
            "role": "Plans and writes code changes inside an isolated worktree.",
            "capability": "worktree_write",
            "model_tier": "wb_omp",
            "instructions": "Implement small, verified changes in demo-repo.",
            "schedule_cron": "",
            "enabled": true,
            "updated_at": "2026-12-03T11:00:00Z"
        },
        {
            "id": "forge",
            "name": "Forge",
            "role": "Runs repository checks and command-line tasks with your approval.",
            "capability": "worktree_write",
            "model_tier": "tier0_local_gpu",
            "instructions": "Ask before running commands in demo-repo.",
            "schedule_cron": "",
            "enabled": true,
            "updated_at": "2026-12-03T13:00:00Z"
        }
    ])
}

fn policy_label(policy: &str) -> &'static str {
    if policy == "agy-only" {
        "Antigravity only"
    } else {
        "Eva chooses"
    }
}

/// The agents the preview offers for runs: id, label, whether its program is installed.
const PREVIEW_PROFILES: [(&str, &str, bool); 7] = [
    ("omp-gemini", "Gemini on Vertex", true),
    ("omp-claude", "Claude subscription (omp)", true),
    ("omp-codex", "Codex (omp)", true),
    ("claude-cli", "Claude subscription", true),
    ("codex-cli", "Codex", false),
    ("pi", "Pi", false),
    ("agy-cli", "Antigravity (Gemini subscription)", true),
];
/// `[workbench] default_profile` in the preview's settings file.
const PREVIEW_FILE_PROFILE: &str = "omp-gemini";

fn preview_profile_installed(st: &PreviewState, id: &str) -> bool {
    if id == "agy-cli" {
        return st.route_agy_installed;
    }
    PREVIEW_PROFILES.iter().any(|(p, _, installed)| *p == id && *installed)
}

fn preview_profile_label(id: &str) -> &str {
    PREVIEW_PROFILES
        .iter()
        .find(|(p, _, _)| *p == id)
        .map(|(_, label, _)| *label)
        .unwrap_or(id)
}

fn workbench_route_json(st: &PreviewState) -> Value {
    let policy = st.route_policy.as_str();
    let detail = if policy == "agy-only" {
        "Every run uses the Antigravity command line on your server with your Gemini subscription. Nothing falls back to another provider."
    } else {
        "Eva picks the agent for each task from the ones installed on your server."
    };
    let profiles: Vec<Value> = PREVIEW_PROFILES
        .iter()
        .map(|(id, label, _)| {
            json!({
                "id": id,
                "label": label,
                "installed": preview_profile_installed(st, id),
                "allowed": policy != "agy-only" || *id == "agy-cli"
            })
        })
        .collect();
    let mut body = json!({
        "policy": policy,
        "policy_label": policy_label(policy),
        "source": st.route_source,
        "changed_at": st.route_changed_at,
        "detail": detail,
        "agy": {
            "installed": st.route_agy_installed,
            "version": if st.route_agy_installed { Some("1.0.0") } else { None },
            "enforced_by_wb": true
        },
        "default_profile": st.route_first_pick.as_deref().unwrap_or(PREVIEW_FILE_PROFILE),
        "run_profile": if policy == "agy-only" { "agy-cli" } else { st.route_first_pick.as_deref().unwrap_or(PREVIEW_FILE_PROFILE) },
        "allow_new_folder": true,
        "run_folders": PREVIEW_RUN_FOLDERS
            .iter()
            .map(|(kind, path, name)| json!({ "kind": kind, "path": path, "name": name, "exists": true, "inside": true }))
            .collect::<Vec<Value>>(),
        "profiles": profiles,
        "workflows": [
            { "id": "explain-loop", "label": "Plan first, then build", "detail": "Writes a plan, waits for your approval, then builds and checks." },
            { "id": "sdlc", "label": "Plan and build", "detail": "Writes a plan, then builds and checks without stopping for approval." },
            { "id": "direct", "label": "Straight through", "detail": "Runs the same stages without stopping for approval." }
        ]
    });
    if st.models.first_pick_feature {
        body["default_profile_source"] = json!(if st.route_first_pick.is_some() { "owner" } else { "config" });
        body["can_set_default_profile"] = json!(true);
    }
    body
}

type Refusal = (&'static str, Value);

fn refusal(status: &'static str, code: &str, error: String) -> Refusal {
    (status, json!({ "error": error, "code": code }))
}

/// `PUT /api/workbench/route`: `policy` and/or `default_profile`; nothing is stored unless all of it is accepted.
fn put_workbench_route(st: &mut PreviewState, body: &[u8]) -> Result<(), Refusal> {
    let Ok(input) = serde_json::from_slice::<Value>(body) else {
        return Err(refusal(
            "422 Unprocessable Entity",
            "invalid_policy",
            "The body must be JSON like {\"policy\": \"agy-only\"}.".into(),
        ));
    };
    let has_policy = input.get("policy").is_some();
    let has_profile = st.models.first_pick_feature && input.get("default_profile").is_some();
    if !has_policy && !has_profile {
        return Err(refusal(
            "422 Unprocessable Entity",
            "invalid_policy",
            "policy must be \"default\" or \"agy-only\".".into(),
        ));
    }
    let mut policy = None;
    if has_policy {
        let normalized = input["policy"]
            .as_str()
            .map(|s| s.trim().to_ascii_lowercase())
            .and_then(|s| match s.as_str() {
                "default" => Some("default"),
                "agy-only" => Some("agy-only"),
                _ => None,
            });
        let Some(p) = normalized else {
            return Err(refusal(
                "422 Unprocessable Entity",
                "invalid_policy",
                "policy must be \"default\" or \"agy-only\".".into(),
            ));
        };
        if p == "agy-only" && !st.route_agy_installed {
            return Err(refusal(
                "409 Conflict",
                "agy_missing",
                "Antigravity (agy) is not installed on the server, so runs cannot be limited to it. The route was not changed.".into(),
            ));
        }
        policy = Some(p);
    }
    let mut first_pick = st.route_first_pick.clone();
    if has_profile {
        first_pick = match &input["default_profile"] {
            Value::Null => None,
            Value::String(raw) if raw.trim().is_empty() => None,
            Value::String(raw) => {
                let id = raw.trim();
                if !PREVIEW_PROFILES.iter().any(|(p, _, _)| *p == id) {
                    return Err(refusal(
                        "422 Unprocessable Entity",
                        "unknown_profile",
                        format!("Eva does not know an agent called \u{201c}{id}\u{201d}, so the first pick was not changed."),
                    ));
                }
                if !preview_profile_installed(st, id) {
                    return Err(refusal(
                        "409 Conflict",
                        "profile_missing",
                        format!(
                            "{} is not installed on the server, so Eva cannot pick it first. The first pick was not changed.",
                            preview_profile_label(id)
                        ),
                    ));
                }
                Some(id.to_string())
            }
            _ => {
                return Err(refusal(
                    "422 Unprocessable Entity",
                    "unknown_profile",
                    "The first pick must be the name of an agent, so it was not changed.".into(),
                ))
            }
        };
    }
    if let Some(p) = policy {
        st.route_policy = p.to_string();
    }
    st.route_first_pick = first_pick;
    st.route_source = "owner".to_string();
    st.route_changed_at = Some("2026-12-03T16:42:00Z".to_string());
    Ok(())
}

/// One sample model in the preview's settings file, in file order.
struct SampleLane {
    id: &'static str,
    label: &'static str,
    kind: &'static str,
    kind_label: &'static str,
    model: Option<&'static str>,
    fast_model: Option<&'static str>,
    host: Option<&'static str>,
    off_in_file: bool,
    read_only: bool,
    purposes: &'static [&'static str],
}

const ALL_PURPOSES: &[&str] = &["reasoning", "fast_tool", "compaction"];

/// The models of the scenario's settings file, in file order (the same ones `/api/local/lanes` lists).
fn sample_lanes(scenario: PreviewScenario) -> Vec<SampleLane> {
    let local = SampleLane {
        id: "local-gpu",
        label: "Local GPU (Qwen 2.5 Coder 14B)",
        kind: "openai",
        kind_label: "OpenAI-compatible server",
        model: Some("qwen2.5-coder-14b"),
        fast_model: None,
        host: Some("127.0.0.1"),
        off_in_file: false,
        read_only: false,
        purposes: ALL_PURPOSES,
    };
    let vertex = SampleLane {
        id: "vertex-main",
        label: "Google Vertex (Gemini)",
        kind: "vertex",
        kind_label: "Google Vertex",
        model: Some("gemini-pro"),
        fast_model: Some("gemini-flash"),
        host: None,
        off_in_file: false,
        read_only: false,
        purposes: ALL_PURPOSES,
    };
    match scenario {
        PreviewScenario::NothingSetUp => Vec::new(),
        PreviewScenario::ModelFoundNoLane => vec![
            SampleLane { off_in_file: true, ..local },
            SampleLane { off_in_file: true, ..vertex },
        ],
        PreviewScenario::Default | PreviewScenario::AllDone => vec![
            local,
            vertex,
            SampleLane {
                id: "cli-backup",
                label: "Command-line backup",
                kind: "cli",
                kind_label: "Command-line tool",
                model: None,
                fast_model: None,
                host: None,
                off_in_file: false,
                read_only: true,
                purposes: &["reasoning"],
            },
            SampleLane {
                id: "remote-off",
                label: "gpu-box (Qwen 2.5 Coder 32B)",
                kind: "openai",
                kind_label: "OpenAI-compatible server",
                model: Some("qwen2.5-coder-32b"),
                fast_model: None,
                host: Some("gpu-box.example.com"),
                off_in_file: true,
                read_only: false,
                purposes: ALL_PURPOSES,
            },
        ],
    }
}

/// Indexes into `lanes` in the order Eva tries them: the owner's order first, then the file order.
fn effective_lane_order(lanes: &[SampleLane], order: &[String]) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::with_capacity(lanes.len());
    for id in order {
        if let Some(i) = lanes.iter().position(|l| l.id == id) {
            if !out.contains(&i) {
                out.push(i);
            }
        }
    }
    for i in 0..lanes.len() {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

fn lane_off_by(lane: &SampleLane, off: &[String]) -> Option<&'static str> {
    if lane.off_in_file {
        Some("config")
    } else if off.iter().any(|id| id == lane.id) {
        Some("owner")
    } else {
        None
    }
}

fn lane_not_ready<'a>(mo: &'a PreviewModelOrder, id: &str) -> Option<&'a str> {
    mo.not_ready.iter().find(|(lane, _)| lane == id).map(|(_, why)| why.as_str())
}

fn model_order_json(scenario: PreviewScenario, mo: &PreviewModelOrder) -> Value {
    let lanes = sample_lanes(scenario);
    let order = effective_lane_order(&lanes, if mo.stored { &mo.order } else { &[] });
    let off: &[String] = if mo.stored { &mo.off } else { &[] };
    let mut answers_first: Option<&str> = None;
    let rows: Vec<Value> = order
        .iter()
        .map(|&i| {
            let lane = &lanes[i];
            let off_by = lane_off_by(lane, off);
            let not_ready = lane_not_ready(mo, lane.id);
            if answers_first.is_none() && off_by.is_none() && not_ready.is_none() {
                answers_first = Some(lane.id);
            }
            json!({
                "id": lane.id,
                "label": lane.label,
                "kind": lane.kind,
                "kind_label": lane.kind_label,
                "model": lane.model,
                "fast_model": lane.fast_model,
                "host": lane.host,
                "on": off_by.is_none(),
                "off_by": off_by,
                "ready": not_ready.is_none(),
                "not_ready_reason": not_ready,
                "read_only": lane.read_only,
                "purposes": lane.purposes,
            })
        })
        .collect();
    let mut notes: Vec<&str> = Vec::new();
    if mo.stored {
        notes.push("A reply that is already being written keeps the models it started with.");
    }
    json!({
        "source": if mo.stored { "owner" } else { "config" },
        "changed_at": if mo.stored { mo.changed_at.clone() } else { None },
        "changed_by": if mo.stored { Some("app") } else { None },
        "answers_first": answers_first,
        "lanes": rows,
        "config_order": lanes.iter().map(|l| l.id).collect::<Vec<_>>(),
        "notes": notes,
    })
}

fn order_storage_error() -> Value {
    json!({
        "error": "Eva could not save the new order, so nothing was changed. Try again in a moment.",
        "code": "storage_error"
    })
}

/// Reads a list of model ids from a `PUT` body; every id must be in the file, and only once.
fn order_id_list(
    lanes: &[SampleLane],
    value: &Value,
    what: &str,
) -> Result<Vec<String>, Refusal> {
    let Some(items) = value.as_array() else {
        return Err(refusal(
            "400 Bad Request",
            "bad_request",
            format!("{what} must be a list of model names, so nothing was changed."),
        ));
    };
    let mut ids: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.as_str() else {
            return Err(refusal(
                "400 Bad Request",
                "bad_request",
                format!("{what} must be a list of model names, so nothing was changed."),
            ));
        };
        let id = id.trim().to_string();
        ids.push(id);
    }
    for id in &ids {
        if !lanes.iter().any(|l| l.id == id) {
            let (status, mut body) = refusal(
                "422 Unprocessable Entity",
                "unknown_lane",
                format!("There is no model called \u{201c}{id}\u{201d} in Eva\u{2019}s settings file, so nothing was changed."),
            );
            body["lane"] = json!(id);
            return Err((status, body));
        }
    }
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            let label = lanes.iter().find(|l| l.id == id).map(|l| l.label).unwrap_or(id);
            let (status, mut body) = refusal(
                "422 Unprocessable Entity",
                "duplicate_lane",
                format!("{label} is listed twice. Name each model once; nothing was changed."),
            );
            body["lane"] = json!(id);
            return Err((status, body));
        }
    }
    Ok(ids)
}

/// `PUT /api/models/order`: `order`, `off` and `first`, checked in full before anything is stored.
fn put_model_order(scenario: PreviewScenario, mo: &mut PreviewModelOrder, body: &[u8]) -> Result<(), Refusal> {
    let lanes = sample_lanes(scenario);
    let input: Value = match serde_json::from_slice(body) {
        Ok(v @ Value::Object(_)) => v,
        _ => {
            return Err(refusal(
                "400 Bad Request",
                "bad_request",
                "Eva could not read that change. Send the new order, the models to leave out, or the one to use first.".into(),
            ))
        }
    };
    let has = |k: &str| input.get(k).is_some();
    if !has("order") && !has("off") && !has("first") {
        return Err(refusal(
            "400 Bad Request",
            "bad_request",
            "Eva could not read that change. Send the new order, the models to leave out, or the one to use first.".into(),
        ));
    }
    let mut order = if mo.stored { mo.order.clone() } else { Vec::new() };
    let mut off = if mo.stored { mo.off.clone() } else { Vec::new() };
    if has("order") {
        order = order_id_list(&lanes, &input["order"], "The new order")?;
    }
    if has("off") {
        off = order_id_list(&lanes, &input["off"], "The models to leave out")?;
    }
    if has("first") {
        let Some(first) = input["first"].as_str().map(str::trim) else {
            return Err(refusal(
                "400 Bad Request",
                "bad_request",
                "The model to use first must be one name, so nothing was changed.".into(),
            ));
        };
        let Some(lane) = lanes.iter().find(|l| l.id == first) else {
            let (status, mut body) = refusal(
                "422 Unprocessable Entity",
                "unknown_lane",
                format!("There is no model called \u{201c}{first}\u{201d} in Eva\u{2019}s settings file, so nothing was changed."),
            );
            body["lane"] = json!(first);
            return Err((status, body));
        };
        if lane.off_in_file {
            let (status, mut body) = refusal(
                "409 Conflict",
                "off_in_file",
                format!(
                    "{} is switched off in Eva\u{2019}s settings file. Switch it on at the computer with `eva lanes on {}` and restart Eva.",
                    lane.label, lane.id
                ),
            );
            body["lane"] = json!(lane.id);
            return Err((status, body));
        }
        let effective: Vec<String> = effective_lane_order(&lanes, &order)
            .into_iter()
            .map(|i| lanes[i].id.to_string())
            .collect();
        order = std::iter::once(first.to_string())
            .chain(effective.into_iter().filter(|id| id != first))
            .collect();
        off.retain(|id| id != first);
    }
    let any_on = lanes.iter().any(|l| lane_off_by(l, &off).is_none());
    if !lanes.is_empty() && !any_on && !off.is_empty() {
        return Err(refusal(
            "422 Unprocessable Entity",
            "nothing_left_on",
            "At least one model has to stay switched on, so this change was not made.".into(),
        ));
    }
    if mo.fail_storage {
        return Err(("500 Internal Server Error", order_storage_error()));
    }
    mo.stored = true;
    mo.order = order;
    mo.off = off;
    mo.changed_at = Some(rfc3339_utc(unix_now()));
    Ok(())
}

/// `/api/local/lanes` follows the order Eva uses now; a model the owner left out shows `enabled: false`.
fn follow_model_order(lanes_json: &mut Value, scenario: PreviewScenario, mo: &PreviewModelOrder) {
    if !mo.stored {
        return;
    }
    let lanes = sample_lanes(scenario);
    let order = effective_lane_order(&lanes, &mo.order);
    let Some(list) = lanes_json["lanes"].as_array_mut() else {
        return;
    };
    let rank = |id: &str| {
        lanes
            .iter()
            .position(|l| l.id == id)
            .and_then(|i| order.iter().position(|&o| o == i))
            .unwrap_or(usize::MAX)
    };
    list.sort_by_key(|lane| rank(lane["id"].as_str().unwrap_or("")));
    for lane in list.iter_mut() {
        let id = lane["id"].as_str().unwrap_or("").to_string();
        if mo.off.iter().any(|o| *o == id) {
            lane["enabled"] = json!(false);
        }
    }
}

const WORK_LEVELS: [&str; 3] = ["safe", "balanced", "turbo"];
const FACTORY_LEVELS: [&str; 3] = ["guarded", "assisted", "autonomous"];

fn work_level_rank(id: &str) -> Option<usize> {
    WORK_LEVELS.iter().position(|l| *l == id)
}

fn work_level_title(id: &str) -> &'static str {
    match id {
        "safe" => "Safe",
        "turbo" => "Turbo",
        _ => "Balanced",
    }
}

fn factory_level_title(id: &str) -> &'static str {
    match id {
        "assisted" => "Assisted",
        "autonomous" => "Autonomous",
        _ => "Guarded",
    }
}

/// Highest factory level each safety level allows: safe → guarded, balanced → assisted, turbo → autonomous.
fn factory_level_ceiling(work_level: &str) -> usize {
    work_level_rank(work_level).unwrap_or(0)
}

fn add_effective_level(item: &mut Value, work_level: &str) {
    let own = item["level"].as_str().unwrap_or("guarded").to_ascii_lowercase();
    let own_rank = FACTORY_LEVELS.iter().position(|l| *l == own).unwrap_or(0);
    let ceiling = factory_level_ceiling(work_level);
    let effective = FACTORY_LEVELS[own_rank.min(ceiling)];
    item["effective_level"] = json!(effective);
    if own_rank > ceiling {
        item["level_note"] = json!(format!(
            "Runs as {} because this computer is at the {} level.",
            factory_level_title(effective),
            work_level_title(work_level)
        ));
    }
}

fn above_work_level_refusal(factory_level: &str, work_level: &str) -> Option<Value> {
    let rank = FACTORY_LEVELS.iter().position(|l| *l == factory_level)?;
    if rank <= factory_level_ceiling(work_level) {
        return None;
    }
    let needs = WORK_LEVELS[rank];
    let command = format!("eva level {needs}");
    Some(json!({
        "error": format!(
            "{} needs the {} safety level, and this computer is at {}. Switch it on at the computer Eva runs on: {command}",
            factory_level_title(factory_level),
            work_level_title(needs),
            work_level_title(work_level)
        ),
        "code": "above_work_level",
        "work_level": work_level,
        "needs": needs,
        "command": command
    }))
}

fn set_preview_work_level(st: &mut PreviewState, level: &str, set_from: &str) {
    if st.work_level == level {
        return;
    }
    let at = format!("2026-12-04T10:{:02}:00Z", st.next_work_level_change % 60);
    st.next_work_level_change += 1;
    st.factory_revision += 1;
    let previous = std::mem::replace(&mut st.work_level, level.to_string());
    st.work_level_history.insert(
        0,
        json!({ "at": at, "from": previous, "to": level, "set_from": set_from }),
    );
    st.work_level_history.truncate(20);
    st.work_level_set_at = Some(at);
    st.work_level_set_from = Some(set_from.to_string());
}

const PHONE_CODE_SECONDS: u64 = 600;
const PHONE_PREVIEW_CODE: &str = "0f3c9a6e5b7d41c2a8e9f0b1c2d3e4f5";

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `2026-12-05T10:15:00Z` for Unix seconds (UTC), without a date crate.
fn rfc3339_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

/// A stand-in code picture: three corner squares and a fixed pattern, dark on white, quiet zone included.
fn phone_preview_qr_svg() -> String {
    const SIZE: usize = 21;
    const QUIET: usize = 4;
    let finder = |x: usize, y: usize| -> Option<bool> {
        for (ox, oy) in [(0, 0), (SIZE - 7, 0), (0, SIZE - 7)] {
            if (ox..ox + 7).contains(&x) && (oy..oy + 7).contains(&y) {
                let (dx, dy) = (x - ox, y - oy);
                let ring = dx == 0 || dy == 0 || dx == 6 || dy == 6;
                let core = (2..=4).contains(&dx) && (2..=4).contains(&dy);
                return Some(ring || core);
            }
        }
        None
    };
    let mut path = String::new();
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dark = finder(x, y).unwrap_or((x * 7 + y * 13 + x * y) % 3 == 0);
            if dark {
                path.push_str(&format!("M{} {}h1v1h-1z", x + QUIET, y + QUIET));
            }
        }
    }
    let full = SIZE + 2 * QUIET;
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {full} {full}\" shape-rendering=\"crispEdges\"><rect width=\"{full}\" height=\"{full}\" fill=\"#ffffff\"/><path fill=\"#000000\" d=\"{path}\"/></svg>"
    )
}

fn phone_status_json(phone: &PreviewPhone) -> Value {
    json!({
        "waiting": phone.waiting_until.is_some(),
        "expires_at": phone.waiting_until.map(rfc3339_utc),
        // The preview only makes codes for a phone (Settings > Phone).
        "waiting_for": phone.waiting_until.map(|_| "phone"),
        "last_claim": phone.last_claim,
        "saved_urls": ["https://eva.example.com"]
    })
}

fn phone_start_json(until: u64) -> Value {
    let urls = [
        ("http://192.168.1.20:4310", "same_network"),
        ("http://studio.tail1234.ts.net:4310", "vpn"),
        ("https://eva.example.com", "internet"),
    ];
    let link = format!(
        "eva://pair?v=1&name=studio&u=http%3A%2F%2F192.168.1.20%3A4310&u=http%3A%2F%2Fstudio.tail1234.ts.net%3A4310&u=https%3A%2F%2Feva.example.com&code={PHONE_PREVIEW_CODE}"
    );
    json!({
        "code": PHONE_PREVIEW_CODE,
        "link": link,
        "urls": urls.iter().map(|(u, _)| *u).collect::<Vec<_>>(),
        "addresses": urls.iter().map(|(u, k)| json!({ "url": u, "kind": k })).collect::<Vec<_>>(),
        "name": "studio",
        "expires_at": rfc3339_utc(until),
        "ttl_seconds": PHONE_CODE_SECONDS,
        "qr_svg": phone_preview_qr_svg(),
        "listening": { "bind": "0.0.0.0:4310", "loopback_only": false },
        "notes": [
            "Plain http on a home network is not encrypted. Use it only on a network you trust."
        ]
    })
}

fn phone_unreachable_json() -> Value {
    json!({
        "code": null,
        "link": null,
        "urls": [],
        "addresses": [],
        "name": "studio",
        "expires_at": null,
        "ttl_seconds": null,
        "qr_svg": null,
        "listening": { "bind": "127.0.0.1:4310", "loopback_only": true },
        "notes": [
            "Eva only listens on this computer, so a phone cannot reach it yet.",
            "Same Wi-Fi: run eva serve lan --apply, then restart Eva.",
            "Anywhere: put this computer on a VPN such as Tailscale and run eva phone again.",
            "Public address: set up an https address through a tunnel or reverse proxy, then run eva phone --url https://eva.example.com."
        ]
    })
}

fn work_level_json(st: &PreviewState) -> Value {
    let current_rank = work_level_rank(&st.work_level).unwrap_or(0);
    let mut raise_commands = serde_json::Map::new();
    for (rank, id) in WORK_LEVELS.iter().enumerate() {
        if rank > current_rank {
            raise_commands.insert((*id).to_string(), json!(format!("eva level {id}")));
        }
    }
    json!({
        "level": st.work_level,
        "set_at": st.work_level_set_at,
        "set_from": st.work_level_set_from,
        "levels": [
            {
                "id": "safe",
                "title": "Safe",
                "tagline": "Eva asks first.",
                "summary": "Workers plan, then wait for your go-ahead. They may read and edit files inside the project's own work copy, and run only the project's own checks. Nothing is deleted, pushed, installed or sent anywhere without your approval.",
                "without_asking": [
                    "Read and edit files inside the project's own work copy",
                    "Run the project's own checks"
                ],
                "asks_first": [
                    "Starting work on a plan",
                    "Deleting, pushing or installing anything",
                    "Sending anything off this computer"
                ],
                "factory_levels": ["guarded"]
            },
            {
                "id": "balanced",
                "title": "Balanced",
                "tagline": "Eva works, and stops at risky steps.",
                "summary": "Workers edit files and run commands inside the work copy without asking. A run stops and asks when it meets a risky step: deleting outside the work copy, force-pushing, installing software, changing protected files, running as administrator.",
                "without_asking": [
                    "Edit files inside the work copy",
                    "Run commands inside the work copy"
                ],
                "asks_first": [
                    "Deleting outside the work copy",
                    "Force-pushing",
                    "Installing software",
                    "Changing protected files",
                    "Running as administrator"
                ],
                "factory_levels": ["guarded", "assisted"]
            },
            {
                "id": "turbo",
                "title": "Turbo",
                "tagline": "Workers can change or delete files without asking.",
                "summary": "Workers can run any command your account can run, including deleting files anywhere you can. Work sessions and Chat still follow their own approval rules.",
                "without_asking": [
                    "Any command your user account can run",
                    "Deleting files anywhere you can"
                ],
                "asks_first": [],
                "factory_levels": ["guarded", "assisted", "autonomous"],
                "limits": [
                    "Each worker’s own permission checks still apply.",
                    "Use a spare machine or a container for this level."
                ]
            }
        ],
        "raise_commands": raise_commands,
        "history": st.work_level_history
    })
}

fn local_look_json(folder: &str) -> Value {
    json!({
        "schema_version": 1,
        "folder": folder,
        "languages": [
            { "name": "Rust", "files": 12, "bytes": 48210 }
        ],
        "build_tools": [
            { "name": "Cargo", "file": "Cargo.toml", "certainty": "found" }
        ],
        "ci_files": [],
        "agent_rules": [
            { "path": "AGENTS.md", "tool": "Generic", "bytes": 1420 }
        ],
        "size": {
            "files": 18,
            "bytes": 62400,
            "largest": []
        },
        "git": {
            "is_repo": true,
            "branch": "main",
            "clean": true,
            "remote_hosts": ["example.com"]
        },
        "risks": [],
        "limits": [],
        "proposed_check": {
            "commands": ["cargo test"],
            "reason": "Runs the standard verification commands for cargo.",
            "evidence": ["Cargo.toml"]
        }
    })
}

fn local_factory_graph_json(factory: &Value) -> Value {
    let name = factory["name"].as_str().unwrap_or("demo-app");
    let folder = factory["folder"].as_str().unwrap_or("/home/user/demo-repo");
    let level = factory["level"].as_str().unwrap_or("guarded");
    let autonomous = factory["autonomous"].as_bool().unwrap_or(false);
    let checks_proven = factory["checks_proven"].as_bool().unwrap_or(true);
    let worker = factory["worker"].as_str().unwrap_or("auto");
    let mut nodes = vec![
        json!({
            "id": "intake",
            "kind": "intake",
            "label": "Intake",
            "summary": format!("Open an isolated worktree of {folder}."),
            "why": "Keeps every run isolated from your working checkout and loads the folder's rules before work starts.",
            "risk": "A missing rules file or dirty base state can steer the worker in the wrong direction.",
            "removable": false
        }),
        json!({
            "id": "plan",
            "kind": "plan",
            "label": "Plan",
            "summary": format!("Worker '{worker}' plans the change before editing any file."),
            "why": "Forces the worker to map affected files and steps before touching code.",
            "risk": "An under-specified task can produce a plan that solves the wrong problem.",
            "removable": true
        }),
    ];
    if level == "guarded" {
        nodes.push(json!({
            "id": "approval",
            "kind": "approval",
            "label": "Approval",
            "summary": "Pause after planning and wait for a person to approve before any file changes.",
            "why": "Gives a human a clear checkpoint before the worker writes to the repository.",
            "risk": "Runs stay paused until someone reviews and approves the plan.",
            "removable": true
        }));
    }
    nodes.extend([
        json!({
            "id": "build",
            "kind": "build",
            "label": "Build",
            "summary": format!("Worker '{worker}' edits code inside the isolated worktree."),
            "why": "Applies the planned changes without touching your main working tree.",
            "risk": "A large or ambiguous task can cause broad edits that are harder to review.",
            "removable": false
        }),
        json!({
            "id": "check",
            "kind": "check",
            "label": "Check",
            "summary": "Run the proven check commands against the changed files.",
            "why": "Verifies the build and tests pass before anything is delivered.",
            "risk": "Weak or skipped tests can let a broken change look green.",
            "removable": false
        }),
        json!({
            "id": "repair",
            "kind": "repair",
            "label": "Repair",
            "summary": "If checks fail, feed the error output back to the worker for another pass.",
            "why": "Fixes routine compiler and test errors automatically within the retry cap.",
            "risk": "Repeated retries can burn time if the root cause needs a different approach.",
            "removable": true
        }),
        json!({
            "id": "guard",
            "kind": "guard",
            "label": "Guard",
            "summary": "Check that protected paths were not modified without permission.",
            "why": "Prevents automated edits from weakening tests or build configuration.",
            "risk": "If the worker engine does not enforce protected paths, rely on human review.",
            "removable": false
        }),
        json!({
            "id": "deliver",
            "kind": "deliver",
            "label": "Deliver",
            "summary": "Save the verified result onto a branch for review.",
            "why": "Keeps your main branch untouched until you decide to merge.",
            "risk": "Unreviewed branches can pile up if nobody merges or cleans them up.",
            "removable": false
        }),
        json!({
            "id": "notice",
            "kind": "notice",
            "label": "Notice",
            "summary": "Record the run outcome and notify you when it finishes or needs input.",
            "why": "Gives a clear audit trail of what ran and what changed.",
            "risk": "Ignored notices can leave paused runs waiting.",
            "removable": true
        }),
    ]);
    let mut links = Vec::new();
    for pair in nodes.windows(2) {
        if let (Some(a), Some(b)) = (pair[0]["id"].as_str(), pair[1]["id"].as_str()) {
            links.push(json!({ "from": a, "to": b }));
        }
    }
    links.push(json!({ "from": "repair", "to": "build" }));
    json!({
        "name": name,
        "level": level,
        "autonomous": autonomous,
        "autonomous_mark": if autonomous { Some("[AUTONOMOUS]") } else { None },
        "checks_proven": checks_proven,
        "folder": folder,
        "worker": worker,
        "protected_paths": ["tests/**", "Cargo.toml", "Cargo.lock"],
        "protection_enforced": false,
        "nodes": nodes,
        "links": links
    })
}

fn overview_json(fixture: &FixtureData, st: &PreviewState) -> Value {
    let active: Vec<Value> = fixture
        .runs
        .iter()
        .filter(|r| matches!(r["state"].as_str(), Some("running" | "waiting")))
        .take(5)
        .map(strip_run_detail_fields)
        .collect();
    let waiting = fixture
        .runs
        .iter()
        .filter(|r| r["state"].as_str() == Some("waiting"))
        .count();
    let running = fixture
        .runs
        .iter()
        .filter(|r| r["state"].as_str() == Some("running"))
        .count();
    let mut recent: Vec<Value> = fixture
        .runs
        .iter()
        .filter(|r| matches!(r["state"].as_str(), Some("done" | "failed" | "stopped")))
        .map(strip_run_detail_fields)
        .collect();
    recent.sort_by(|a, b| {
        let bf = b["finished_at"].as_str().unwrap_or("");
        let af = a["finished_at"].as_str().unwrap_or("");
        bf.cmp(af)
    });
    recent.truncate(5);

    let pending_approvals = st
        .approvals
        .iter()
        .filter(|a| a["status"].as_str() == Some("pending"))
        .count();

    json!({
        "version": env!("CARGO_PKG_VERSION"),
        "pending_approvals": pending_approvals,
        "dots": preview_dots_json(),
        "runs": {
            "available": true,
            "active": active,
            "waiting": waiting,
            "running": running,
            "recent": recent,
            "route": {
                "policy": st.route_policy,
                "policy_label": policy_label(&st.route_policy),
            }
        }
    })
}

fn extract_hh_mm(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    for i in 0..bytes.len() {
        if i + 4 < bytes.len()
            && bytes[i].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2] == b':'
            && bytes[i + 3].is_ascii_digit()
            && bytes[i + 4].is_ascii_digit()
        {
            let hh: u8 = text[i..i + 2].parse().ok()?;
            let mm: u8 = text[i + 3..i + 5].parse().ok()?;
            if hh < 24 && mm < 60 {
                return Some(format!("{hh:02}:{mm:02}"));
            }
        }
    }
    None
}

fn extract_every_hours(lower: &str) -> Option<u64> {
    let idx = lower.find("every ")?;
    let rest = &lower[idx + 6..];
    let first = rest.split_whitespace().next()?;
    let n: u64 = first.parse().ok()?;
    if (1..=168).contains(&n) && rest.contains("hour") {
        return Some(n);
    }
    None
}

fn preview_draft_routine(text: &str) -> Value {
    let lower = text.to_ascii_lowercase();
    let (schedule, understood, unsure) = if lower.contains("when a run fails")
        || lower.contains("whenever a run fails")
        || lower.contains("after a run fails")
    {
        (
            json!({ "kind": "after_run", "when": "failed" }),
            "After a Work run fails".to_string(),
            false,
        )
    } else if lower.contains("when a run succeeds")
        || lower.contains("whenever a run succeeds")
        || lower.contains("after a run succeeds")
    {
        (
            json!({ "kind": "after_run", "when": "done" }),
            "After a Work run succeeds".to_string(),
            false,
        )
    } else if lower.contains("after every run")
        || lower.contains("after each run")
        || lower.contains("after a run")
    {
        (
            json!({ "kind": "after_run", "when": "any" }),
            "After each Work run".to_string(),
            false,
        )
    } else if lower.contains("weekday") {
        let time = extract_hh_mm(text).unwrap_or_else(|| "07:30".to_string());
        (
            json!({ "kind": "weekdays", "time": time }),
            format!("Weekdays at {time}"),
            false,
        )
    } else if lower.contains("every day") || lower.contains("daily") {
        let time = extract_hh_mm(text).unwrap_or_else(|| "08:00".to_string());
        (
            json!({ "kind": "daily", "time": time }),
            format!("Every day at {time}"),
            false,
        )
    } else if let Some(hours) = extract_every_hours(&lower) {
        let label = if hours == 1 {
            "Every hour".to_string()
        } else {
            format!("Every {hours} hours")
        };
        (json!({ "kind": "every_hours", "hours": hours }), label, false)
    } else {
        (json!({ "kind": "manual" }), "By hand".to_string(), true)
    };

    let name_words: Vec<&str> = text.split_whitespace().take(5).collect();
    let raw_name = name_words.join(" ");
    let name = if raw_name.is_empty() {
        "New routine".to_string()
    } else {
        raw_name.trim_end_matches([',', '.', ';', ':']).to_string()
    };

    let kind = schedule["kind"].as_str().unwrap_or("manual");
    let capabilities = preview_routine_capabilities(text, kind, "", false, false, "own");
    json!({
        "routine": {
            "name": name,
            "prompt": text,
            "agent": "eva",
            "schedule": schedule,
            "enabled": true,
            "plugins": []
        },
        "understood": understood,
        "unsure": unsure,
        "capabilities": capabilities
    })
}

fn preview_routine_capabilities(
    prompt: &str,
    schedule_kind: &str,
    schedule_on: &str,
    has_plugins: bool,
    has_sites: bool,
    browser: &str,
) -> Value {
    let watches_folder = schedule_kind == "new_files";
    let has_folder = watches_folder;
    let private = watches_folder || (has_sites && browser != "own");
    let can_web = !private;
    let mut can = Vec::new();
    if can_web {
        can.push("read the web");
    }
    if has_sites {
        can.push("read the listed websites");
    }
    if has_plugins {
        can.push("use the chosen apps");
    }
    can.push("write you an answer");
    let first = if watches_folder {
        let folder = if schedule_on.trim().is_empty() {
            "its watched folder"
        } else {
            schedule_on.trim()
        };
        format!(
            "This routine gets new and changed files from {folder}, has no other folder of yours, and cannot run commands."
        )
    } else {
        "This routine has no folder of yours and cannot run commands.".to_string()
    };
    let second = match can.as_slice() {
        [only] => format!("It can {only}."),
        [a, b] => format!("It can {a} and {b}."),
        [rest @ .., last] => format!("It can {} and {last}.", rest.join(", ")),
        [] => "It can write you an answer.".to_string(),
    };
    let lower = prompt.to_ascii_lowercase();
    let asks_path = lower.contains("~/")
        || lower.contains("./")
        || lower.contains("../")
        || lower.contains("/home/")
        || lower.contains("/users/")
        || lower.contains("/tmp/")
        || lower.contains("folder")
        || lower.contains("directory");
    let asks_cmd = lower.contains("run test")
        || lower.contains("run the test")
        || lower.contains("cargo test")
        || lower.contains("npm test")
        || lower.contains("run a command")
        || lower.contains("shell command")
        || lower.contains("run commands");
    let warning = (!has_folder && asks_path) || asks_cmd;
    json!({
        "note": format!("{first} {second}"),
        "warning": warning,
        "has_folder": has_folder,
        "can_run_commands": false
    })
}

fn is_valid_hh_mm(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return false;
    }
    if !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return false;
    }
    let hh: u8 = raw[0..2].parse().unwrap_or(99);
    let mm: u8 = raw[3..5].parse().unwrap_or(99);
    hh < 24 && mm < 60
}

fn validate_routine_input(input: &Value) -> Result<(), (&'static str, &'static str)> {
    let name = input["name"].as_str().unwrap_or("").trim();
    if name.is_empty() {
        return Err(("Give this routine a name.", "name"));
    }
    let prompt = input["prompt"].as_str().unwrap_or("").trim();
    if prompt.is_empty() {
        return Err(("Write what Eva should do.", "prompt"));
    }
    let schedule = &input["schedule"];
    let kind = schedule["kind"].as_str().unwrap_or("");
    match kind {
        "manual" => {}
        "daily" | "weekdays" | "weekly" | "monthly" | "once" => {
            let time = schedule["time"].as_str().unwrap_or("");
            if !time.split(',').all(is_valid_hh_mm) {
                return Err(("Enter a time in 24-hour format, such as 08:00.", "schedule"));
            }
        }
        "every_hours" => {
            let hours = schedule["hours"].as_u64().unwrap_or(0);
            if !(1..=168).contains(&hours) {
                return Err(("Choose between 1 and 168 hours.", "schedule"));
            }
        }
        "after_run" => {
            let when = schedule["when"].as_str().unwrap_or("").trim();
            if !matches!(when, "any" | "failed" | "done") {
                return Err(("Choose which finished runs should start this routine.", "schedule"));
            }
        }
        "after_routine" | "page_changes" | "new_files" => {
            if schedule["on"].as_str().unwrap_or("").trim().is_empty() {
                return Err(("Say what should start this routine.", "schedule"));
            }
        }
        _ => {
            return Err(("Choose how often this routine should run.", "schedule"));
        }
    }
    Ok(())
}

fn build_preview_routine(
    id: &str,
    input: &Value,
    created_at: &str,
    last_run: Option<Value>,
) -> Value {
    let name = input["name"].as_str().unwrap_or("").trim();
    let prompt = input["prompt"].as_str().unwrap_or("").trim();
    let agent = input["agent"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("eva");
    let enabled = input["enabled"].as_bool().unwrap_or(true);
    let plugins: Vec<String> = input["plugins"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let kind = input["schedule"]["kind"].as_str().unwrap_or("manual");
    let schedule = match kind {
        "daily" | "weekdays" => {
            let time = input["schedule"]["time"].as_str().unwrap_or("08:00").trim();
            json!({ "kind": kind, "time": time })
        }
        "weekly" | "monthly" | "once" => {
            json!({ "kind": kind, "time": input["schedule"]["time"], "on": input["schedule"]["on"] })
        }
        "every_hours" => {
            let hours = input["schedule"]["hours"].as_u64().unwrap_or(6);
            json!({ "kind": "every_hours", "hours": hours })
        }
        "after_run" => {
            let when = match input["schedule"]["when"].as_str().unwrap_or("any").trim() {
                "failed" => "failed",
                "done" => "done",
                _ => "any",
            };
            json!({ "kind": "after_run", "when": when })
        }
        "after_routine" | "page_changes" | "new_files" => {
            json!({ "kind": kind, "on": input["schedule"]["on"], "hours": input["schedule"]["hours"] })
        }
        _ => json!({ "kind": "manual" }),
    };

    let mut obj = serde_json::Map::new();
    obj.insert("id".into(), json!(id));
    obj.insert("name".into(), json!(name));
    obj.insert("prompt".into(), json!(prompt));
    obj.insert("agent".into(), json!(agent));
    obj.insert("schedule".into(), schedule);
    obj.insert("enabled".into(), json!(enabled));
    obj.insert("plugins".into(), json!(plugins));
    obj.insert("created_at".into(), json!(created_at));
    obj.insert("updated_at".into(), json!("2026-12-04T07:05:00Z"));
    let has_sites = input["sites"].as_array().is_some_and(|a| !a.is_empty());
    let browser = input["browser"].as_str().unwrap_or("own");
    let on = input["schedule"]["on"].as_str().unwrap_or("");
    obj.insert(
        "capabilities".into(),
        preview_routine_capabilities(prompt, kind, on, !plugins.is_empty(), has_sites, browser),
    );
    if enabled && !matches!(kind, "manual" | "after_run" | "after_routine" | "page_changes" | "new_files") {
        obj.insert("next_run_at".into(), json!("2026-12-05T07:30:00Z"));
    }
    if let Some(run) = last_run {
        if !run.is_null() {
            obj.insert("last_run".into(), run);
        }
    }
    Value::Object(obj)
}

fn preview_provider_presets() -> Value {
    json!({
        "sign_in_preview":true,
        "openrouter":{"efforts":model_connections::effort_choices("openrouter")},
        "xai":{"base_url":"https://api.x.ai/v1", "model":"grok-4.7", "efforts":model_connections::effort_choices("xai")},
        "deepseek":{"base_url":"https://api.deepseek.com/v1", "model":"deepseek-flash",
            "efforts":model_connections::effort_choices("deepseek")},
        "compatible": model_connections::HOSTED_APIS.map(|(id, name, base_url)| json!({
            "id": id, "name": name, "base_url": base_url,
            "model": match id { "anthropic" => "claude-opus-5-6", "gemini" => "gemini-helium", _ => "" }
        }))
    })
}

fn build_preview_model_router(st: &PreviewState, checked_at: &str, scenario: PreviewScenario) -> Value {
    let mut lanes = local_lanes_json(checked_at, scenario);
    follow_model_order(&mut lanes, scenario, &st.models);
    let lane_list = lanes["lanes"].as_array().cloned().unwrap_or_default();
    let preferred_vp = st.model_router_preferred_vendor.as_deref();
    let default_sp = st.default_shared_provider.as_deref();
    let mut routes: Vec<Value> = Vec::new();
    for sp in &st.shared_providers {
        let id = sp["id"].as_str().unwrap_or("");
        let model = sp["model"].as_str().unwrap_or("");
        let effort = sp["reasoning_effort"].as_str().unwrap_or("");
        let provider = sp["provider"].as_str().unwrap_or("openrouter");
        let preset_id = if provider == "openrouter" {
            let bare = model.strip_prefix("openrouter/").unwrap_or(model);
            if effort.is_empty() || effort == "auto" {
                format!("openrouter/{bare}")
            } else {
                format!("openrouter/{bare}:{effort}")
            }
        } else {
            model.to_string()
        };
        let is_def = preferred_vp.is_none() && default_sp == Some(id);
        let (cat, cat_label, auth_source) = model_connections::category_meta(sp);
        let free_only = provider == "openrouter" && model_connections::is_free_model(model);
        let levels = model_connections::thinking_levels_for(sp);
        let mut route = json!({
            "kind": "shared_provider",
            "id": id,
            "label": sp["label"],
            "can_add_model": model_connections::can_add_model(sp),
            "can_change_model": sp["account_id"].is_null() && sp["provider"] != "eva_local",
            "host": sp["base_url"], "provider_id": provider,
            "free_only": free_only,
            "category": cat,
            "category_label": cat_label,
            "auth_source": auth_source,
            "thinking_levels": levels,
            "effort_choices": model_connections::effort_choices_for(sp),
            "default_thinking": effort,
            "provider": model_connections::provider_name(sp),
            "model": preset_id,
            "preset_id": preset_id,
            "detail": "Chat with Eva Native, OMP and Pi. Work with Eva Native, OMP and FreeHand where supported.",
            "connection_id":format!("shared:{id}"),"raw_model":model,"reasoning_effort":effort,
            "can_set_default":true,
            "ready": true,
            "reachable": true,
            "available": true,
            "active": is_def,
            "is_default": is_def,
            "compatible_harnesses": ["eva", "omp", "freehand", "pi"],
        });
        if sp["account_id"].is_string() {
            route["account_id"] = sp["account_id"].clone();
            route["account_label"] = sp["account_label"].clone();
        }
        routes.push(route);
    }
    let first_ready = lane_list.iter().position(|lane| lane["enabled"] == true && lane["reachable"] == true);
    for (index, l) in lane_list.iter().enumerate() {
        let is_def = preferred_vp.is_none() && default_sp.is_none() && first_ready == Some(index);
        let lane_kind = l["kind"].as_str().unwrap_or("").to_ascii_lowercase();
        let (cat, cat_label, auth_source, levels): (&str, &str, &str, Vec<&str>) =
            if lane_kind.contains("local") || lane_kind.contains("ollama") || lane_kind.contains("llama") {
                ("local", "Local", "local_server", Vec::new())
            } else if lane_kind.contains("vertex") {
                ("cloud", "Vertex AI", "google_adc", vec!["low", "medium", "high"])
            } else if lane_kind.contains("openrouter") {
                ("federated_api", "OpenRouter", "api_account", Vec::new())
            } else {
                ("cloud", "Cloud", "api_account", Vec::new())
            };
        routes.push(json!({
            "kind": "lane",
            "id": l["id"],
            "label": l["label"],
            "provider": l["kind"],
            "model": l["label"],
            "detail": l["detail"],
            "category": cat,
            "category_label": cat_label,
            "auth_source": auth_source,
            "thinking_levels": levels,
            "default_thinking": "",
            "enabled": l["enabled"],
            "ready": l["enabled"] == true && l["reachable"] == true,
            "can_set_default": l["enabled"] == true,
            "reachable": l["reachable"],
            "available": l["enabled"].as_bool().unwrap_or(false) && l["reachable"].as_bool().unwrap_or(false),
            "active": is_def,
            "compatible_harnesses": ["eva"],
        }));
    }
    routes.push(json!({
        "kind": "vendor_profile",
        "id": "vp_preview_codex",
        "label": "Codex (ChatGPT account)",
        "agent": "codex",
        "provider": "ChatGPT account",
        "model": "gpt-5.3-codex",
        "model_display": "gpt-5.3-codex",
        "detail": "Sign-in profile",
        "category": "subscription",
        "category_label": "Subscription",
        "auth_source": "linked_profile",
        "thinking_levels": [],
        "default_thinking": "",
        "ready": true,
        "reachable": true,
        "available": true,
        "preferred": preferred_vp == Some("vp_preview_codex"),
        "active": preferred_vp == Some("vp_preview_codex"),
        "compatible_harnesses": ["codex"],
    }));
    let sign_ins = agent_profiles::rows(st);
    for profile in &sign_ins {
        routes.push(json!({
            "kind":"vendor_profile", "id":profile["id"], "agent":profile["agent"],
            "label":profile["label"], "model":profile["model"], "provider":"Preview only",
            "category": "subscription", "category_label": "Subscription", "auth_source": "linked_profile",
            "thinking_levels": [], "default_thinking": "",
            "ready":profile["ready"], "active":profile["preferred"],
            "can_set_default":profile["chat_allowed"],
        }));
    }
    let active_default = routes
        .iter()
        .find(|r| r["active"].as_bool() == Some(true))
        .cloned()
        .unwrap_or(Value::Null);
    let mut catalog: Vec<Value> = Vec::new();
    if matches!(scenario, PreviewScenario::Default | PreviewScenario::AllDone) {
        let omp_entries = [
            ("anthropic/claude-sonnet-4", "anthropic", "Anthropic", "Claude Sonnet 4", "medium", true),
            ("google/gemini-2.5-flash", "google", "Google Vertex", "Gemini 2.5 Flash", "low", false),
            ("openai/gpt-5", "openai", "OpenAI Codex", "GPT-5", "high", false),
        ];
        for (selector, prov, prov_label, model_label, def_think, is_def_omp) in omp_entries {
            catalog.push(json!({
                "id": format!("omp_model:{selector}"),
                "kind": "omp_model",
                "category": "subscription",
                "category_label": "Subscription",
                "group_label": format!("{prov_label} · Subscription"),
                "auth_source": "existing_subscription",
                "is_default": is_def_omp,
                "is_chat_default": is_def_omp && st.chat_engine == "omp",
                "is_work_default": is_def_omp && default_sp.is_none(),
                "engine": "omp",
                "provider": prov,
                "provider_label": prov_label,
                "model": selector,
                "model_label": model_label,
                "selector": selector,
                "connection_id": "",
                "account_id": "",
                "thinking_levels": ["low", "medium", "high", "xhigh", "max"],
                "default_thinking": def_think,
                "reasoning": true,
                "ready": true,
                "can_use_in_chat": true,
                "can_use_in_work": true,
                "can_change_model": false,
                "free_only": false,
                "detail": "Ready via OMP local sign-in"
            }));
        }
        for (cli_id, cli_label, prov, prov_label) in [
            ("claude", "Claude Code", "anthropic", "Anthropic"),
            ("codex", "Codex CLI", "openai", "OpenAI Codex"),
        ] {
            catalog.push(json!({
                "id": format!("detected_cli:{cli_id}"),
                "kind": "detected_cli",
                "category": "subscription",
                "category_label": "Subscription",
                "group_label": "Subscriptions on this PC",
                "auth_source": "existing_subscription",
                "is_default": false,
                "is_chat_default": false,
                "is_work_default": false,
                "engine": cli_id,
                "provider": prov,
                "provider_label": prov_label,
                "model": "",
                "model_label": cli_label,
                "selector": cli_id,
                "connection_id": "",
                "account_id": "",
                "thinking_levels": [],
                "default_thinking": "",
                "reasoning": false,
                "ready": true,
                "can_use_in_chat": true,
                "can_use_in_work": true,
                "can_change_model": false,
                "free_only": false,
                "detail": format!("Ready via local {cli_label} sign-in")
            }));
        }
    }
    for r in &routes {
        let rkind = r["kind"].as_str().unwrap_or("");
        let rid = r["id"].as_str().unwrap_or("");
        catalog.push(json!({
            "id": format!("{rkind}:{rid}"),
            "kind": rkind,
            "category": r["category"],
            "category_label": r["category_label"],
            "group_label": r["category_label"],
            "auth_source": r["auth_source"],
            "is_default": r["active"] == true,
            "is_chat_default": r["active"] == true,
            "is_work_default": rkind == "shared_provider" && r["active"] == true,
            "engine": if rkind == "vendor_profile" { r["agent"].clone() } else { json!("harness") },
            "provider": r["provider"],
            "provider_label": r["provider"],
            "model": r["raw_model"].as_str().or_else(|| r["model"].as_str()).unwrap_or(""),
            "model_label": r["label"],
            "selector": r["preset_id"].as_str().or_else(|| r["model"].as_str()).unwrap_or(rid),
            "connection_id": r["connection_id"].as_str().unwrap_or(""),
            "account_id": r["account_id"].as_str().unwrap_or(""),
            "thinking_levels": r["thinking_levels"],
            "default_thinking": r["default_thinking"],
            "reasoning": r["thinking_levels"].as_array().is_some_and(|a| !a.is_empty()),
            "ready": r["ready"] == true,
            "can_use_in_chat": r["ready"] == true,
            "can_use_in_work": r["ready"] == true,
            "can_change_model": r["can_change_model"] == true,
            "free_only": r["free_only"] == true,
            "detail": r["detail"]
        }));
    }
    let engine_label = match st.chat_engine.as_str() {
        "omp" => "OMP",
        "freehand" => "FreeHand",
        "claude" => "Claude Code",
        "codex" => "Codex",
        "pi" => "Pi",
        _ => "Eva Native",
    };
    let active_chat = if active_default.is_object() {
        json!({
            "engine": st.chat_engine,
            "engine_label": engine_label,
            "category": active_default["category"],
            "category_label": active_default["category_label"],
            "provider": active_default["provider"],
            "provider_label": active_default["provider"],
            "model": active_default["raw_model"].as_str().or_else(|| active_default["model"].as_str()).unwrap_or(""),
            "model_label": active_default["label"],
            "thinking_level": active_default["reasoning_effort"].as_str().unwrap_or(""),
            "account_id": active_default["connection_id"].as_str().unwrap_or(""),
            "preset": active_default["preset_id"].as_str().unwrap_or(""),
            "ready": active_default["ready"] == true
        })
    } else {
        json!({
            "engine": st.chat_engine,
            "engine_label": engine_label,
            "category": "",
            "category_label": "",
            "provider": "",
            "provider_label": "",
            "model": "",
            "model_label": "",
            "thinking_level": "",
            "account_id": "",
            "preset": "",
            "ready": false
        })
    };
    let active_work = if active_default["kind"] == "shared_provider" {
        json!({
            "harness": "omp",
            "harness_label": "OMP",
            "category": active_default["category"],
            "category_label": active_default["category_label"],
            "provider": active_default["provider"],
            "provider_label": active_default["provider"],
            "model": active_default["raw_model"].as_str().or_else(|| active_default["model"].as_str()).unwrap_or(""),
            "model_label": active_default["label"],
            "thinking_level": active_default["reasoning_effort"].as_str().unwrap_or(""),
            "account_id": active_default["connection_id"].as_str().unwrap_or(""),
            "preset": active_default["preset_id"].as_str().unwrap_or(""),
            "ready": true
        })
    } else if matches!(scenario, PreviewScenario::Default | PreviewScenario::AllDone) {
        json!({
            "harness": "omp",
            "harness_label": "OMP",
            "category": "subscription",
            "category_label": "Subscription",
            "provider": "anthropic",
            "provider_label": "Anthropic",
            "model": "anthropic/claude-sonnet-4",
            "model_label": "anthropic/claude-sonnet-4",
            "thinking_level": "medium",
            "account_id": "",
            "preset": "default",
            "ready": true
        })
    } else {
        json!({
            "harness": "eva",
            "harness_label": "Eva Native",
            "category": "",
            "category_label": "",
            "provider": "",
            "provider_label": "",
            "model": "",
            "model_label": "",
            "thinking_level": "",
            "account_id": "",
            "preset": "",
            "ready": false
        })
    };
    let fallback_order: Vec<Value> = lane_list
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let lane_kind = l["kind"].as_str().unwrap_or("").to_ascii_lowercase();
            let cat = if lane_kind.contains("local") || lane_kind.contains("ollama") || lane_kind.contains("llama") {
                "local"
            } else if lane_kind.contains("openrouter") {
                "federated_api"
            } else {
                "cloud"
            };
            json!({
                "id": l["id"],
                "label": l["label"],
                "category": cat,
                "provider": l["kind"],
                "model": l["label"],
                "thinking_level": "",
                "on": l["enabled"] == true,
                "ready": l["enabled"] == true && l["reachable"] == true,
                "is_first": i == 0
            })
        })
        .collect();
    json!({
        "active_default": active_default,
        "active_summary": {
            "chat": active_chat,
            "work": active_work,
            "fallback_order": fallback_order
        },
        "catalog": catalog,
        "omp_default_model": if matches!(scenario, PreviewScenario::Default | PreviewScenario::AllDone) { json!("anthropic/claude-sonnet-4") } else { Value::Null },
        "omp_default_thinking": if matches!(scenario, PreviewScenario::Default | PreviewScenario::AllDone) { json!("medium") } else { Value::Null },
        "provider_presets": preview_provider_presets(),
        "routes": routes,
        "shared_providers": st.shared_providers,
        "lanes": lane_list,
        "order": st.models.order,
        "vendor_profiles": sign_ins,
        "api_connections": [],
        "servers": local_servers_json(checked_at, scenario)["endpoints"]
    })
}

fn write_json(
    stream: &mut TcpStream,
    status: &str,
    value: &Value,
    head_only: bool,
) -> io::Result<()> {
    let body = serde_json::to_vec(value).unwrap_or_default();
    write_response(
        stream,
        status,
        "application/json; charset=utf-8",
        &body,
        head_only,
    )
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    head_only: bool,
) -> io::Result<()> {
    response_bytes(stream, status, content_type, body, head_only, false)
}

fn response_bytes(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    head_only: bool,
    keep_alive: bool,
) -> io::Result<()> {
    let connection = if keep_alive { "keep-alive" } else { "close" };
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Content-Security-Policy: {CSP}\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Cache-Control: no-store\r\n\
         Connection: {connection}\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    if !head_only {
        stream.write_all(body)?;
    }
    stream.flush()?;
    if !keep_alive {
        let _ = stream.shutdown(std::net::Shutdown::Write);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs_shots::{DOC_SHOTS, MAX_DOC_IMAGE_BYTES};
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("crates/eva-web must sit two levels below repo root")
            .to_path_buf()
    }

    fn http_get_json(addr: SocketAddr, path: &str) -> Value {
        let mut stream = TcpStream::connect(addr).expect("connect to preview server");
        let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).expect("write request");
        let mut raw = String::new();
        stream.read_to_string(&mut raw).expect("read response");
        let (_, body) = raw
            .split_once("\r\n\r\n")
            .expect("HTTP response must have header/body separator");
        serde_json::from_str(body).expect("response body must be valid JSON")
    }

    fn extract_sidebar_routes(index_html: &str) -> BTreeSet<String> {
        let mut routes = BTreeSet::new();
        let mut rest = index_html;
        while let Some(idx) = rest.find("data-route=\"") {
            rest = &rest[idx + "data-route=\"".len()..];
            if let Some(end) = rest.find('"') {
                let route = &rest[..end];
                if !route.is_empty() {
                    routes.insert(route.to_string());
                }
                rest = &rest[end + 1..];
            } else {
                break;
            }
        }
        routes
    }

    fn is_external_or_anchor(target: &str) -> bool {
        target.is_empty()
            || target.starts_with('#')
            || target.starts_with("http://")
            || target.starts_with("https://")
            || target.starts_with("mailto:")
            || target.starts_with("data:")
    }

    fn clean_relative_target(raw: &str) -> Option<&str> {
        let trimmed = raw.trim().trim_matches(|c| c == '<' || c == '>');
        let path_part = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .split('#')
            .next()
            .unwrap_or("")
            .split('?')
            .next()
            .unwrap_or("");
        if is_external_or_anchor(path_part) {
            None
        } else {
            Some(path_part)
        }
    }

    fn extract_markdown_and_html_targets(markdown: &str) -> Vec<String> {
        let mut targets = Vec::new();
        let mut in_fence = false;
        let mut fence_char = '\0';

        for line in markdown.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                let ch = trimmed.chars().next().unwrap();
                if !in_fence {
                    in_fence = true;
                    fence_char = ch;
                } else if ch == fence_char {
                    in_fence = false;
                }
                continue;
            }
            if in_fence {
                continue;
            }

            // Strip inline code spans (`...`) so code examples are not parsed as links.
            let mut stripped = String::with_capacity(line.len());
            let mut in_code = false;
            for ch in line.chars() {
                if ch == '`' {
                    in_code = !in_code;
                } else if !in_code {
                    stripped.push(ch);
                }
            }

            // 1. Markdown links and images: [...](target)
            let bytes = stripped.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b']' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
                    let start = i + 2;
                    let mut depth = 1usize;
                    let mut j = start;
                    while j < bytes.len() && depth > 0 {
                        if bytes[j] == b'(' {
                            depth += 1;
                        } else if bytes[j] == b')' {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        j += 1;
                    }
                    if depth == 0 {
                        if let Some(target) = clean_relative_target(&stripped[start..j]) {
                            targets.push(target.to_string());
                        }
                        i = j + 1;
                        continue;
                    }
                }
                i += 1;
            }

            // 2. HTML attributes: href="...", src="...", srcset="..."
            for attr in ["href=\"", "src=\"", "srcset=\""] {
                let mut rest = stripped.as_str();
                while let Some(idx) = rest.find(attr) {
                    rest = &rest[idx + attr.len()..];
                    if let Some(end) = rest.find('"') {
                        let val = &rest[..end];
                        if attr == "srcset=\"" {
                            for entry in val.split(',') {
                                if let Some(target) = clean_relative_target(entry) {
                                    targets.push(target.to_string());
                                }
                            }
                        } else if let Some(target) = clean_relative_target(val) {
                            targets.push(target.to_string());
                        }
                        rest = &rest[end + 1..];
                    } else {
                        break;
                    }
                }
            }
        }
        targets
    }

    #[test]
    fn first_steps_shots_and_sidebar_views_are_covered() {
        let index = asset("index.html").expect("embedded index.html");
        let html = std::str::from_utf8(index.bytes).expect("index.html must be UTF-8");
        let routes = extract_sidebar_routes(html);
        assert!(
            routes.contains("first-steps"),
            "index.html must include the first-steps sidebar route"
        );
        for view in &routes {
            assert!(
                DOC_SHOTS
                    .iter()
                    .any(|s| s.view == Some(view.as_str()) && !s.dark),
                "sidebar view `{view}` has no desktop light picture in DOC_SHOTS"
            );
        }
        assert!(
            DOC_SHOTS
                .iter()
                .any(|s| s.file == "first-steps.png" && s.view == Some("first-steps") && !s.dark),
            "DOC_SHOTS must include first-steps.png"
        );

        let root = repo_root();
        for img in ["docs/images/first-steps.png", "docs/images/first-steps-phone.png"] {
            let path = root.join(img);
            let meta = fs::metadata(&path)
                .unwrap_or_else(|e| panic!("missing screenshot {}: {e}", path.display()));
            assert!(
                meta.len() > 0 && meta.len() <= MAX_DOC_IMAGE_BYTES,
                "{} size {} must be within 1..={MAX_DOC_IMAGE_BYTES} bytes",
                path.display(),
                meta.len()
            );
        }

        // Fresh-state preview data shows nothing done yet (no lanes, no local servers,
        // agents check failing, no ready packs).
        let server = PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
            .expect("bind NothingSetUp preview server")
            .spawn();
        let lanes = http_get_json(server.addr(), "/api/local/lanes");
        assert!(lanes["lanes"].as_array().unwrap().is_empty());
        let servers = http_get_json(server.addr(), "/api/local/servers");
        assert!(servers["endpoints"].as_array().unwrap().is_empty());
        let doctor = http_get_json(server.addr(), "/api/local/doctor");
        assert!(doctor["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "agents" && r["status"] == "skip"));
        let packs = http_get_json(server.addr(), "/api/local/packs");
        assert!(packs["packs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["status"]["state"] != "ready"));
        server.stop();
    }

    #[test]
    fn markdown_relative_links_and_images_exist() {
        let root = repo_root();
        let mut md_files = vec![root.join("README.md")];
        let docs_dir = root.join("docs");
        for entry in fs::read_dir(&docs_dir).expect("read docs/") {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|e| e.to_str()) == Some("md") {
                md_files.push(path);
            }
        }
        md_files.sort();
        assert!(
            md_files.iter().any(|p| p.ends_with("docs/first-steps.md")),
            "docs/first-steps.md must exist"
        );

        let mut broken = Vec::new();
        let mut checked = 0usize;
        for md in &md_files {
            let content = fs::read_to_string(md)
                .unwrap_or_else(|e| panic!("read {} failed: {e}", md.display()));
            let base = md.parent().expect("markdown file has parent dir");
            for target in extract_markdown_and_html_targets(&content) {
                checked += 1;
                let resolved = base.join(&target);
                if !resolved.exists() {
                    broken.push(format!(
                        "{} -> {} (resolved: {})",
                        md.strip_prefix(&root).unwrap_or(md).display(),
                        target,
                        resolved.display()
                    ));
                }
            }
        }
        assert!(checked > 0, "expected to check at least one relative link");
        assert!(
            broken.is_empty(),
            "broken relative links/images found:\n{}",
            broken.join("\n")
        );
    }

    #[test]
    fn preview_reuses_asset_connections_and_closes_after_api_response() {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let mut stream = TcpStream::connect(server.addr()).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        for path in ["/", "/ui/markdown.js", "/api/local/update-status"] {
            write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive\r\n\r\n").unwrap();
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            assert!(headers.starts_with("HTTP/1.1 200 OK"), "{path}: {headers}");
            let size: usize = headers.lines().find_map(|h| h.strip_prefix("Content-Length: ")).unwrap().parse().unwrap();
            let mut body = vec![0; size];
            reader.read_exact(&mut body).unwrap();
            if let Some(item) = asset(path) {
                assert_eq!(body, item.bytes);
                assert!(headers.contains("Connection: keep-alive"));
            } else {
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["current_version"], env!("CARGO_PKG_VERSION"));
                assert!(headers.contains("Connection: close"));
            }
        }
        assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn preview_serves_update_status_and_remote_machine_badges() {
        let server = PreviewServer::bind("127.0.0.1:0")
            .expect("bind default preview server")
            .spawn();

        let status = http_get_json(server.addr(), "/api/local/update-status");
        assert_eq!(status["current_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(status["install_mode"], "bundle");
        assert_eq!(status["data_dir"], "/home/user/.eva-runtime");
        assert_eq!(status["config_path"], "/home/user/.eva-runtime/eva.toml");
        assert!(status["platform"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(status["backup_hint"].as_str().is_some_and(|s| s.contains("eva update --check")));

        let factories = http_get_json(server.addr(), "/api/local/factories");
        let factory_machines = factories["machines"].as_array().expect("factories machines array");
        assert!(factory_machines.iter().any(|m| m == "gpu-box"));
        let factory_list = factories["factories"].as_array().expect("factories array");
        assert!(factory_list.iter().any(|f| f["name"] == "demo-app" && f.get("machine").is_none()));
        assert!(factory_list.iter().any(|f| f["name"] == "demo-worker" && f["machine"] == "gpu-box"));

        let remote_only = http_get_json(server.addr(), "/api/local/factories?machine=gpu-box");
        let remote_list = remote_only["factories"].as_array().expect("remote factories array");
        assert_eq!(remote_list.len(), 1);
        assert_eq!(remote_list[0]["machine"], "gpu-box");

        let runs = http_get_json(server.addr(), "/api/runs?scope=all&limit=100");
        let run_machines = runs["machines"].as_array().expect("runs machines array");
        assert!(run_machines.iter().any(|m| m == "gpu-box"));
        let run_list = runs["runs"].as_array().expect("runs array");
        let remote_run = run_list
            .iter()
            .find(|r| r["machine"] == "gpu-box")
            .expect("expected a remote run on gpu-box");
        assert!(remote_run.get("task").is_none(), "remote run summary must omit task");
        assert!(remote_run.get("timeline").is_none(), "remote run summary must omit timeline");
        assert!(remote_run.get("result").is_none(), "remote run summary must omit result");

        let local_runs = http_get_json(server.addr(), "/api/runs?scope=all&machine=local");
        assert!(local_runs["runs"]
            .as_array()
            .expect("local runs array")
            .iter()
            .all(|r| r.get("machine").is_none()));

        server.stop();
    }
}

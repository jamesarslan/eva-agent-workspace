//! `eva usage [--days N] [--json]` and `/usage`: signed-in plan quotas, this conversation's
//! spend/worth, and daily totals by model and account (free, plan and paid strictly apart).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::Args;
use eva_doctor::LaneKeySource;
use eva_plugins::{sign_ins, Vault};
use eva_programs::limits::{
    query_antigravity_limits, query_claude_limits, ProgramLimits, LIMITS_TIMEOUT,
};
use eva_programs::{Agent, Cache as ProgramCache, SignIn as ProgramSignIn};
use eva_tui::{count, Action, Keys, Line, Paint, Role, Screen, Signs};
use eva_turns::gauges::{CostKind, Gauges, Limit, Spend};
use eva_turns::plan_usage::{self, AccountQuota, QuotaCache, QuotaCredits, QuotaWindow};
use serde::Serialize;

use crate::front::counted::{self, AccountLedgerTotal, LedgerRow};
use crate::{eva_data_dir, out_line, print_json, ConfiguredLane, Style};

/// Total wall-clock budget for `eva usage` in the shell (and `/usage` background refresh).
pub(crate) const USAGE_WAIT_CAP: Duration = Duration::from_secs(15);

/// Internal sentinel used while a known signed-in account's first poll is still in flight.
const CHECKING_NOTE: &str = "checking…";

#[derive(Args, Debug, Clone)]
pub(crate) struct UsageArgs {
    /// Days to look back (1 to 90; defaults to 7).
    #[arg(long, default_value_t = 7)]
    pub(crate) days: u64,
}

#[derive(Serialize)]
struct JsonTotals {
    free_tokens: u64,
    plan_tokens: u64,
    plan_worth_usd: Option<f64>,
    plan_unknown_price: bool,
    paid_tokens: u64,
    paid_usd: Option<f64>,
    paid_unknown_price: bool,
}

#[derive(Serialize)]
struct JsonUsage {
    days: u64,
    plans: Vec<AccountQuota>,
    by_model: Vec<LedgerRow>,
    by_account: Vec<AccountLedgerTotal>,
    totals: JsonTotals,
}

pub(crate) fn local_utc_offset_secs() -> i32 {
    chrono::Local::now().offset().local_minus_utc()
}

/// Format a dollar figure cleanly: `"under 1 cent"` below `$0.005`, otherwise `"$X.XX"`.
pub(crate) fn dollars_words(dollars: f64) -> String {
    if dollars < 0.005 {
        "under 1 cent".into()
    } else {
        format!("${dollars:.2}")
    }
}

/// Format one turn's cost/worth for the turn end row (`"1 min 54 s · 34k tokens · ..."`).
/// Plan worth and money really paid are NEVER added together.
pub(crate) fn format_turn_spend(spend: &Spend) -> String {
    let mut parts = Vec::new();
    if spend.paid_used || spend.paid_unknown {
        if spend.paid_unknown {
            parts.push("price not known".into());
        } else if let Some(d) = spend.paid {
            let p = dollars_words(d);
            parts.push(if spend.paid_up_to && d >= 0.005 { format!("up to {p}") } else { p });
        }
    }
    if spend.plan_used || spend.plan_unknown {
        if spend.plan_unknown {
            parts.push("in your plan · price not known".into());
        } else if let Some(w) = spend.plan_worth {
            let p = dollars_words(w);
            let label = if spend.plan_up_to && w >= 0.005 {
                format!("worth up to {p}, in your plan")
            } else {
                format!("worth {p}, in your plan")
            };
            parts.push(label);
        } else {
            parts.push("in your plan".into());
        }
    }
    if parts.is_empty() && spend.free {
        return "free".into();
    }
    parts.join(" · ")
}

/// Format `"This conversation"` cost/worth in `/usage`, ensuring programs of a plan say
/// `"worth $1.12, in your plan"`.
pub(crate) fn format_conversation_cost(gauges: &Gauges) -> String {
    if gauges.spend.has_paid() || gauges.spend.has_plan() {
        return format_turn_spend(&gauges.spend);
    }
    let Some(cost) = gauges.cost else {
        return if gauges.spend.free && !gauges.cost_unknown {
            "free".into()
        } else {
            String::new()
        };
    };
    match cost.kind {
        CostKind::Plan if cost.dollars > 0.0 => {
            format!("worth {}, in your plan", dollars_words(cost.dollars))
        }
        CostKind::Plan => "in your plan".into(),
        _ => crate::chat::facts::cost_words(cost),
    }
}

/// Format the conversation sum for the dim bottom status line.
/// Plan worth and money really paid are NEVER added together.
pub(crate) fn format_status_spend(spend: &Spend) -> String {
    let mut parts = Vec::new();
    if spend.paid_used || spend.paid_unknown {
        if spend.paid_unknown {
            parts.push("price not known".into());
        } else if let Some(d) = spend.paid {
            let p = dollars_words(d);
            parts.push(if spend.paid_up_to && d >= 0.005 { format!("up to {p}") } else { p });
        }
    }
    if spend.plan_used || spend.plan_unknown {
        if spend.plan_unknown {
            parts.push("plan · price not known".into());
        } else if let Some(w) = spend.plan_worth {
            let p = dollars_words(w);
            parts.push(format!("worth {p}, in plan"));
        } else {
            parts.push("plan".into());
        }
    }
    if parts.is_empty() && spend.free {
        return "free".into();
    }
    parts.join(" · ")
}

/// Format one ledger row's cost/worth string (free, plan, paid apart; unknown stays `"price not known"`).
pub(crate) fn format_ledger_worth(kind: &str, dollars: Option<f64>, unknown_price: bool) -> String {
    match kind {
        "free" => "free".into(),
        "plan" => {
            if unknown_price {
                "plan · price not known".into()
            } else if let Some(d) = dollars {
                format!("worth {}, in your plan", dollars_words(d))
            } else {
                "plan · price not known".into()
            }
        }
        _ => {
            if unknown_price {
                "price not known".into()
            } else if let Some(d) = dollars {
                format!("{} paid", dollars_words(d))
            } else {
                "price not known".into()
            }
        }
    }
}

/// Compute separate totals for free, plan worth, and paid money from account ledger rows.
fn compute_totals(by_account: &[AccountLedgerTotal]) -> JsonTotals {
    let mut free_tokens = 0u64;
    let mut plan_tokens = 0u64;
    let mut plan_worth = 0.0f64;
    let mut plan_any = false;
    let mut plan_unknown = false;
    let mut paid_tokens = 0u64;
    let mut paid_usd = 0.0f64;
    let mut paid_any = false;
    let mut paid_unknown = false;

    for row in by_account {
        let tok = row.read + row.reused + row.written;
        match row.kind.as_str() {
            "free" => free_tokens += tok,
            "plan" => {
                plan_any = true;
                plan_tokens += tok;
                if row.unknown_price || row.dollars.is_none() {
                    plan_unknown = true;
                } else if let Some(d) = row.dollars {
                    plan_worth += d;
                }
            }
            _ => {
                paid_any = true;
                paid_tokens += tok;
                if row.unknown_price || row.dollars.is_none() {
                    paid_unknown = true;
                } else if let Some(d) = row.dollars {
                    paid_usd += d;
                }
            }
        }
    }

    JsonTotals {
        free_tokens,
        plan_tokens,
        plan_worth_usd: (plan_any && !plan_unknown).then_some(plan_worth),
        plan_unknown_price: plan_unknown,
        paid_tokens,
        paid_usd: (paid_any && !paid_unknown).then_some(paid_usd),
        paid_unknown_price: paid_unknown,
    }
}

/// One account poll job executed on its own thread so all accounts are asked side by side.
#[derive(Clone, Debug)]
pub(crate) enum PlanPollJob {
    Codex {
        key: String,
        program: String,
        sign_in: eva_turns::codex::SignIn,
        known_signed_in: bool,
    },
    Claude {
        key: String,
        bin: PathBuf,
        known_signed_in: bool,
    },
    Antigravity {
        key: String,
        bin: PathBuf,
        known_signed_in: bool,
    },
    ApiKey {
        key: String,
        service_url: String,
        service_name: String,
        api_key: String,
    },
}

/// Streaming update sent by a parallel plan-poll worker thread.
#[derive(Clone, Debug)]
pub(crate) enum PollUpdate {
    Updated(AccountQuota),
    /// A binary that had not been probed before turned out not to be signed in.
    Absent(String),
    /// Polling failed or returned no new numbers; keep cached numbers if any.
    Unchanged { key: String, known_signed_in: bool, program: String },
}

fn needs_poll(existing: Option<&AccountQuota>, now: u64) -> bool {
    existing.is_none_or(|e| now.saturating_sub(e.last_tried_at) >= plan_usage::MIN_POLL_SECS)
}

fn checking_placeholder(key: String, program: impl Into<String>, now: u64) -> AccountQuota {
    AccountQuota {
        key,
        program: program.into(),
        account: None,
        plan: None,
        windows: Vec::new(),
        credits: None,
        unavailable_note: Some(CHECKING_NOTE.into()),
        fetched_at: 0,
        last_tried_at: now,
        stale: false,
    }
}

fn is_checking(account: &AccountQuota) -> bool {
    !account.has_numbers() && account.unavailable_note.as_deref() == Some(CHECKING_NOTE)
}

fn is_silent_single_line(account: &AccountQuota) -> bool {
    !account.has_numbers() && account.unavailable_note.is_some() && !is_checking(account)
}

/// Immediately read cached plan snapshots and sign-in states from `<EVA_HOME>` without spawning
/// any subprocesses, returning `(initial_rows, jobs_to_poll_in_parallel)`.
pub(crate) fn discover_plan_targets(data: &Path, now: u64) -> (Vec<AccountQuota>, Vec<PlanPollJob>) {
    discover_plan_targets_with(data, now, &|bin| crate::program_lookup::find_agent(bin))
}

pub(crate) fn discover_plan_targets_with(
    data: &Path,
    now: u64,
    finder: &dyn Fn(&str) -> Option<PathBuf>,
) -> (Vec<AccountQuota>, Vec<PlanPollJob>) {
    let cache = QuotaCache::load(data);
    let prog_cache = ProgramCache::load(data);
    let mut seen_keys = BTreeSet::<String>::new();
    let mut active = Vec::<AccountQuota>::new();
    let mut silent = Vec::<AccountQuota>::new();
    let mut jobs = Vec::<PlanPollJob>::new();

    // 1. Codex usual sign-in.
    if finder("codex").is_some() {
        let key = "codex:default".to_string();
        let cached = cache.accounts.get(&key).cloned();
        let known_signed_in = cached.is_some();
        if let Some(mut q) = cached.clone() {
            q.stale = q.fetched_at > 0 && q.fetched_at < now;
            active.push(q);
            seen_keys.insert(key.clone());
        }
        if needs_poll(cached.as_ref(), now) {
            jobs.push(PlanPollJob::Codex {
                key,
                program: "Codex".into(),
                sign_in: eva_turns::codex::SignIn { program: "codex".into(), home: None },
                known_signed_in,
            });
        }
    }

    // 2. Isolated Codex profiles stored in Eva's database.
    for (id, label) in crate::front::accounts::plans(data) {
        let Some(home) = crate::front::accounts::home_of(data, &id) else { continue };
        let key = format!("codex:{id}");
        let program = if label.is_empty() { "Codex".into() } else { format!("Codex · {label}") };
        let cached = cache.accounts.get(&key).cloned();
        if let Some(mut q) = cached.clone() {
            q.program = program.clone();
            q.stale = q.fetched_at > 0 && q.fetched_at < now;
            active.push(q);
        } else {
            active.push(checking_placeholder(key.clone(), &program, now));
        }
        seen_keys.insert(key.clone());
        if needs_poll(cached.as_ref(), now) {
            jobs.push(PlanPollJob::Codex {
                key,
                program,
                sign_in: eva_turns::codex::SignIn { program: "codex".into(), home: Some(home) },
                known_signed_in: true,
            });
        }
    }

    // 3. Eva's own "Sign in with ChatGPT" accounts (`eva-signin-openai`).
    for own in eva_turns::plan::ready(data) {
        let key = format!("chatgpt:{}", own.id);
        seen_keys.insert(key.clone());
        if let Some(mut q) = cache.accounts.get(&key).cloned().filter(|q| q.has_numbers()) {
            q.stale = q.fetched_at > 0 && q.fetched_at < now;
            active.push(q);
        } else {
            silent.push(AccountQuota {
                key,
                program: "ChatGPT".into(),
                account: Some(plan_usage::shorten_email(&own.label)),
                plan: Some("ChatGPT plan".into()),
                windows: Vec::new(),
                credits: None,
                unavailable_note: Some(format!(
                    "does not say how much is left · see {}",
                    eva_turns::plan::sign_in::MANAGE_USAGE
                )),
                fetched_at: 0,
                last_tried_at: now,
                stale: false,
            });
        }
    }

    // 4. Claude Code (`eva_programs::probe::Cache` + `control_request` `get_usage`).
    {
        let key = "claude:default".to_string();
        let cached = cache.accounts.get(&key).cloned();
        let bin = finder(Agent::Claude.binary());
        let cached_prog = bin.as_deref().and_then(|b| prog_cache.get(Agent::Claude, b));
        let signed_out = cached_prog.is_some_and(|p| p.sign_in == ProgramSignIn::No);
        if !signed_out {
            if let Some(bin) = bin {
                let known_signed_in =
                    cached_prog.is_some_and(|p| p.sign_in == ProgramSignIn::Yes);
                if let Some(mut q) = cached.clone() {
                    q.stale = q.fetched_at > 0 && q.fetched_at < now;
                    active.push(q);
                    seen_keys.insert(key.clone());
                } else if known_signed_in {
                    active.push(checking_placeholder(key.clone(), Agent::Claude.label(), now));
                    seen_keys.insert(key.clone());
                }
                if needs_poll(cached.as_ref(), now) {
                    jobs.push(PlanPollJob::Claude { key, bin, known_signed_in });
                }
            } else if let Some(mut q) = cached.filter(|q| q.has_numbers()) {
                q.stale = q.fetched_at > 0 && q.fetched_at < now;
                active.push(q);
                seen_keys.insert(key);
            }
        }
    }

    // 5. Antigravity (`eva_programs::probe::Cache` + `agy usage --json`).
    {
        let key = "program:agy".to_string();
        let cached = cache.accounts.get(&key).cloned();
        let bin = finder(Agent::Antigravity.binary());
        let cached_prog = bin.as_deref().and_then(|b| prog_cache.get(Agent::Antigravity, b));
        let signed_out = cached_prog.is_some_and(|p| p.sign_in == ProgramSignIn::No);
        if !signed_out {
            if let Some(bin) = bin {
                let known_signed_in =
                    cached_prog.is_some_and(|p| p.sign_in == ProgramSignIn::Yes);
                if let Some(mut q) = cached.clone() {
                    q.stale = q.fetched_at > 0 && q.fetched_at < now;
                    active.push(q);
                    seen_keys.insert(key.clone());
                } else if known_signed_in {
                    active.push(checking_placeholder(key.clone(), Agent::Antigravity.label(), now));
                    seen_keys.insert(key.clone());
                }
                if needs_poll(cached.as_ref(), now) {
                    jobs.push(PlanPollJob::Antigravity { key, bin, known_signed_in });
                }
            } else if let Some(mut q) = cached.filter(|q| q.has_numbers()) {
                q.stale = q.fetched_at > 0 && q.fetched_at < now;
                active.push(q);
                seen_keys.insert(key);
            }
        }
    }

    // 6. Configured API-key services (OpenRouter, DeepSeek, Kimi, Z.AI, MiniMax, Venice, OpenCode Go, and others).
    let mut seen_services = BTreeSet::<String>::new();
    for lane in crate::front::models::lanes(data) {
        if lane.kind != "openai" || eva_harness::is_nearby(&lane.reach.base_url) {
            continue;
        }
        let service_url = lane.reach.base_url.trim().trim_end_matches('/');
        if service_url.is_empty() || !seen_services.insert(service_url.to_ascii_lowercase()) {
            continue;
        }
        let Some(api_key) = resolve_key(data, &lane) else { continue };
        let service_name = display_service_name(service_url, &lane.label);
        let key = format!("key:{}", service_url.to_ascii_lowercase());
        seen_keys.insert(key.clone());
        if plan_usage::supports_key_balance(service_url) {
            let cached = cache.accounts.get(&key).cloned();
            if let Some(mut q) = cached.clone() {
                q.program = service_name.clone();
                q.stale = q.fetched_at > 0 && q.fetched_at < now;
                active.push(q);
            } else {
                active.push(checking_placeholder(key.clone(), &service_name, now));
            }
            if needs_poll(cached.as_ref(), now) {
                jobs.push(PlanPollJob::ApiKey {
                    key,
                    service_url: service_url.to_string(),
                    service_name,
                    api_key,
                });
            }
        } else {
            silent.push(AccountQuota::unavailable(key, service_name, None, None, now));
        }
    }

    // 7. Other vendor coding programs (OpenCode, Copilot, Grok, Cursor, Kimi, Qwen, Goose, Gemini):
    // reuse `eva_programs::probe::Cache` sign-in state; one dim line each, ONLY when signed in.
    for agent in Agent::ALL {
        if !matches!(agent, Agent::Acp(_)) {
            continue;
        }
        let key = format!("program:{}", agent.id());
        let Some(bin) = finder(agent.binary()) else { continue };
        let Some(entry) = prog_cache.get(agent, &bin) else { continue };
        if entry.sign_in != ProgramSignIn::Yes {
            continue;
        }
        seen_keys.insert(key.clone());
        if let Some(mut q) = cache.accounts.get(&key).cloned().filter(|q| q.has_numbers()) {
            q.stale = q.fetched_at > 0 && q.fetched_at < now;
            active.push(q);
        } else {
            silent.push(AccountQuota::unavailable(key, agent.label(), None, None, now));
        }
    }

    // 8. Any other cached entries that have real numbers (e.g. recorded from daemon streams).
    for (key, quota) in &cache.accounts {
        if !seen_keys.contains(key) && quota.has_numbers() {
            let mut q = quota.clone();
            q.stale = q.fetched_at > 0 && q.fetched_at < now;
            active.push(q);
        }
    }

    active.extend(silent);
    (active, jobs)
}

/// Spawn one worker thread per job so all accounts are queried side by side.
pub(crate) fn start_plan_polls(
    data: PathBuf,
    jobs: Vec<PlanPollJob>,
    now: u64,
    timeout: Duration,
) -> mpsc::Receiver<PollUpdate> {
    let (tx, rx) = mpsc::channel();
    for job in jobs {
        let tx = tx.clone();
        let data = data.clone();
        std::thread::spawn(move || {
            let update = run_poll_job(&data, job, now, timeout);
            let _ = tx.send(update);
        });
    }
    rx
}

fn run_poll_job(data: &Path, job: PlanPollJob, now: u64, timeout: Duration) -> PollUpdate {
    match job {
        PlanPollJob::Codex { key, program, sign_in, known_signed_in } => {
            let fresh = (|| {
                let acct = eva_turns::codex::account(&sign_in).ok()?;
                if acct["account"]["type"].as_str() != Some("chatgpt") {
                    return None;
                }
                let email = acct["account"]["email"].as_str();
                let acct_plan = acct["account"]["planType"].as_str();
                let report = eva_turns::codex::plan_report(&sign_in)?;
                let mut quota =
                    plan_usage::from_codex_report(&key, email, acct_plan, report, now);
                quota.program = program.clone();
                Some(quota)
            })();
            finish_poll(data, &key, &program, known_signed_in, now, fresh)
        }
        PlanPollJob::Claude { key, bin, known_signed_in } => {
            let polled = query_claude_limits(&bin, timeout);
            match polled {
                Some(limits) => {
                    let saved = QuotaCache::update_account(data, &key, |existing| {
                        quota_from_claude_limits(existing, limits, now)
                    });
                    match saved {
                        Some(q) => PollUpdate::Updated(q),
                        None if !known_signed_in => PollUpdate::Absent(key),
                        None => PollUpdate::Unchanged {
                            key,
                            known_signed_in,
                            program: Agent::Claude.label().into(),
                        },
                    }
                }
                None => {
                    let preserved = mark_failed_attempt(data, &key, now);
                    match preserved {
                        Some(q) => PollUpdate::Updated(q),
                        None => PollUpdate::Unchanged {
                            key,
                            known_signed_in,
                            program: Agent::Claude.label().into(),
                        },
                    }
                }
            }
        }
        PlanPollJob::Antigravity { key, bin, known_signed_in } => {
            let polled = query_antigravity_limits(&bin, timeout);
            match polled {
                Some(limits) => {
                    let saved = QuotaCache::update_account(data, &key, |existing| {
                        quota_from_antigravity_limits(existing, limits, now)
                    });
                    match saved {
                        Some(q) => PollUpdate::Updated(q),
                        None if !known_signed_in => PollUpdate::Absent(key),
                        None => PollUpdate::Unchanged {
                            key,
                            known_signed_in,
                            program: Agent::Antigravity.label().into(),
                        },
                    }
                }
                None => {
                    let preserved = mark_failed_attempt(data, &key, now);
                    match preserved {
                        Some(q) => PollUpdate::Updated(q),
                        None if !known_signed_in => PollUpdate::Absent(key),
                        None => PollUpdate::Unchanged {
                            key,
                            known_signed_in,
                            program: Agent::Antigravity.label().into(),
                        },
                    }
                }
            }
        }
        PlanPollJob::ApiKey { key, service_url, service_name, api_key } => {
            let fresh = plan_usage::fetch_api_key_balance(&service_url, &api_key, now).map(|mut q| {
                q.key = key.clone();
                q.program = service_name.clone();
                q
            });
            finish_poll(data, &key, &service_name, true, now, fresh)
        }
    }
}

fn finish_poll(
    data: &Path,
    key: &str,
    program: &str,
    known_signed_in: bool,
    now: u64,
    fresh: Option<AccountQuota>,
) -> PollUpdate {
    if let Some(mut q) = fresh {
        q.key = key.to_string();
        q.last_tried_at = now;
        if q.has_numbers() && q.fetched_at == 0 {
            q.fetched_at = now;
        }
        q.stale = false;
        QuotaCache::update_account(data, key, |_| Some(q.clone()));
        PollUpdate::Updated(q)
    } else if let Some(preserved) = mark_failed_attempt(data, key, now) {
        PollUpdate::Updated(preserved)
    } else if !known_signed_in {
        PollUpdate::Absent(key.to_string())
    } else {
        PollUpdate::Unchanged {
            key: key.to_string(),
            known_signed_in,
            program: program.to_string(),
        }
    }
}

fn mark_failed_attempt(data: &Path, key: &str, now: u64) -> Option<AccountQuota> {
    QuotaCache::update_account(data, key, |existing| {
        let mut q = existing?;
        q.last_tried_at = now;
        q.stale = q.fetched_at > 0;
        Some(q)
    })
}

/// Convert Claude Code's `control_request` response into an [`AccountQuota`], keeping previously
/// captured stream `rate_limit_event` windows (with their original time) for older programs that
/// return an error on `get_usage`.
pub(crate) fn quota_from_claude_limits(
    existing: Option<AccountQuota>,
    limits: ProgramLimits,
    now: u64,
) -> Option<AccountQuota> {
    let existing_has_numbers = existing.as_ref().is_some_and(AccountQuota::has_numbers);
    if !limits.signed_in && !existing_has_numbers {
        return None;
    }
    let account = limits
        .email
        .map(|e| plan_usage::shorten_email(&e))
        .or_else(|| existing.as_ref().and_then(|e| e.account.clone()));
    let plan = limits
        .plan
        .map(|p| plan_usage::format_plan_name(&p))
        .filter(|s| !s.is_empty())
        .or_else(|| existing.as_ref().and_then(|e| e.plan.clone()));

    if limits.unsupported_command {
        let mut q = existing.unwrap_or_else(|| AccountQuota {
            key: "claude:default".into(),
            program: Agent::Claude.label().into(),
            ..AccountQuota::default()
        });
        q.key = "claude:default".into();
        q.program = Agent::Claude.label().into();
        q.account = account;
        q.plan = plan;
        q.last_tried_at = now;
        q.stale = q.fetched_at > 0 && q.fetched_at < now;
        if !q.has_numbers() {
            q.unavailable_note = Some("Claude Code reports its limit during a conversation".into());
        }
        return Some(q);
    }

    let windows: Vec<QuotaWindow> = limits
        .windows
        .into_iter()
        .map(|w| QuotaWindow {
            label: w.label,
            model: w.scope,
            used_percent: w.used_percent,
            resets_at: w.resets_at,
        })
        .collect();
    let credits = limits.extra.and_then(|ex| {
        if !ex.enabled {
            return None;
        }
        let sym = if ex.currency.as_deref().unwrap_or("USD").eq_ignore_ascii_case("USD") {
            "$"
        } else {
            ""
        };
        let suffix = if sym.is_empty() {
            format!(" {}", ex.currency.as_deref().unwrap_or_default())
        } else {
            String::new()
        };
        let used = ex.used.map(|u| format!("{sym}{u:.2}{suffix} used"));
        let limit = ex.limit.map(|l| format!("{sym}{l:.2}{suffix} limit"));
        let balance = match (ex.limit, ex.used) {
            (Some(l), Some(u)) => Some(format!("{sym}{:.2}{suffix} left", (l - u).max(0.0))),
            _ => None,
        };
        (used.is_some() || limit.is_some() || balance.is_some()).then_some(QuotaCredits {
            unlimited: false,
            balance,
            used,
            limit,
        })
    });

    if !windows.is_empty() || credits.is_some() {
        return Some(AccountQuota {
            key: "claude:default".into(),
            program: Agent::Claude.label().into(),
            account,
            plan,
            windows,
            credits,
            unavailable_note: None,
            fetched_at: now,
            last_tried_at: now,
            stale: false,
        });
    }

    if let Some(mut prev) = existing.filter(AccountQuota::has_numbers) {
        prev.account = account;
        prev.plan = plan;
        prev.last_tried_at = now;
        prev.stale = prev.fetched_at > 0 && prev.fetched_at < now;
        return Some(prev);
    }

    Some(AccountQuota {
        key: "claude:default".into(),
        program: Agent::Claude.label().into(),
        account,
        plan,
        windows: Vec::new(),
        credits: None,
        unavailable_note: Some("Claude Code reports its limit during a conversation".into()),
        fetched_at: 0,
        last_tried_at: now,
        stale: false,
    })
}

/// Convert Antigravity's `agy usage --json` response into an [`AccountQuota`].
pub(crate) fn quota_from_antigravity_limits(
    existing: Option<AccountQuota>,
    limits: ProgramLimits,
    now: u64,
) -> Option<AccountQuota> {
    let windows: Vec<QuotaWindow> = limits
        .windows
        .into_iter()
        .map(|w| QuotaWindow {
            label: w.label,
            model: w.scope,
            used_percent: w.used_percent,
            resets_at: w.resets_at,
        })
        .collect();
    if windows.is_empty() && !limits.signed_in {
        return None;
    }
    let account = limits
        .email
        .map(|e| plan_usage::shorten_email(&e))
        .or_else(|| existing.as_ref().and_then(|e| e.account.clone()));
    let plan = limits
        .plan
        .map(|p| plan_usage::format_plan_name(&p))
        .filter(|s| !s.is_empty())
        .or_else(|| existing.as_ref().and_then(|e| e.plan.clone()));
    Some(AccountQuota {
        key: "program:agy".into(),
        program: Agent::Antigravity.label().into(),
        account,
        plan,
        windows,
        credits: None,
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

pub(crate) fn apply_poll_update(plans: &mut Vec<AccountQuota>, update: PollUpdate, now: u64) {
    match update {
        PollUpdate::Updated(q) => {
            if let Some(slot) = plans.iter_mut().find(|p| p.key == q.key) {
                *slot = q;
            } else {
                let insert_at = plans
                    .iter()
                    .position(is_silent_single_line)
                    .unwrap_or(plans.len());
                plans.insert(insert_at, q);
            }
        }
        PollUpdate::Absent(key) => {
            plans.retain(|p| p.key != key);
        }
        PollUpdate::Unchanged { key, known_signed_in, program } => {
            if let Some(idx) = plans.iter().position(|p| p.key == key) {
                if is_checking(&plans[idx]) {
                    if known_signed_in {
                        plans[idx] = AccountQuota::unavailable(key, program, None, None, now);
                    } else {
                        plans.remove(idx);
                    }
                }
            }
        }
    }
}

fn finalize_checking(plans: &mut Vec<AccountQuota>) {
    plans.retain(|p| !is_checking(p));
}

/// Poll every signed-in account side by side, waiting at most `max_wait` (15 s for `eva usage`).
pub(crate) fn collect_plans_within(data: &Path, max_wait: Duration) -> Vec<AccountQuota> {
    let now = plan_usage::now_epoch();
    let (mut plans, jobs) = discover_plan_targets(data, now);
    if jobs.is_empty() {
        return plans;
    }
    let rx = start_plan_polls(data.to_path_buf(), jobs, now, LIMITS_TIMEOUT.min(max_wait));
    let deadline = Instant::now() + max_wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match rx.recv_timeout(left) {
            Ok(update) => apply_poll_update(&mut plans, update, now),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => break,
        }
    }
    finalize_checking(&mut plans);
    plans
}

/// Refresh the active plan's windows in the background after an answer (at most once a minute),
/// covering Codex, Claude Code, and Antigravity. Updates `meter` limits (skipping expired windows),
/// persists 80 % / 95 % warning tiers across restarts, and passes any new warning lines to `on_warnings`.
pub(crate) fn refresh_active_plan(
    data: &Path,
    connection: Option<&crate::harness_cmd::Connection>,
    program: Option<&(Agent, PathBuf)>,
    chosen: Option<&crate::front::models::Chosen>,
    meter: &eva_turns::LiveMeter,
    on_warnings: impl FnOnce(Vec<String>) + Send + 'static,
) {
    let target = match program {
        Some((Agent::Claude, bin)) => RefreshTarget::Claude { bin: bin.clone() },
        Some((Agent::Antigravity, bin)) => RefreshTarget::Antigravity { bin: bin.clone() },
        _ => match connection.and_then(|c| c.codex_sign_in()) {
            Some(sign_in) => {
                let key = chosen
                    .map(|c| c.account.as_str())
                    // "chatgpt" is Codex's own sign-in on this computer, which is not one of Eva's.
                    .filter(|a| !a.is_empty() && *a != "chatgpt")
                    .map(|a| format!("codex:{a}"))
                    .unwrap_or_else(|| "codex:default".into());
                RefreshTarget::Codex { key, sign_in }
            }
            None => return,
        },
    };
    let data = data.to_path_buf();
    let meter = meter.clone();
    std::thread::spawn(move || {
        let now = plan_usage::now_epoch();
        let offset = local_utc_offset_secs();
        let warnings = refresh_target_once(&data, target, &meter, now, offset, LIMITS_TIMEOUT);
        if !warnings.is_empty() {
            on_warnings(warnings);
        }
    });
}

#[derive(Clone, Debug)]
pub(crate) enum RefreshTarget {
    Codex { key: String, sign_in: eva_turns::codex::SignIn },
    Claude { bin: PathBuf },
    Antigravity { bin: PathBuf },
}

/// Synchronous body of [`refresh_active_plan`], exposed for deterministic stand-in tests.
pub(crate) fn refresh_target_once(
    data: &Path,
    target: RefreshTarget,
    meter: &eva_turns::LiveMeter,
    now: u64,
    utc_offset_secs: i32,
    timeout: Duration,
) -> Vec<String> {
    let key = match &target {
        RefreshTarget::Codex { key, .. } => key.as_str(),
        RefreshTarget::Claude { .. } => "claude:default",
        RefreshTarget::Antigravity { .. } => "program:agy",
    };
    let cache = QuotaCache::load(data);
    let existing = cache.accounts.get(key).cloned();
    let quota = if !needs_poll(existing.as_ref(), now) {
        existing
    } else {
        match target {
            RefreshTarget::Codex { key, sign_in } => {
                let fresh = eva_turns::codex::plan_report(&sign_in)
                    .map(|report| plan_usage::from_codex_report(&key, None, None, report, now));
                if let Some(q) = fresh {
                    QuotaCache::update_account(data, &key, |_| Some(q.clone()));
                    Some(q)
                } else {
                    mark_failed_attempt(data, &key, now)
                }
            }
            RefreshTarget::Claude { bin } => match query_claude_limits(&bin, timeout) {
                Some(limits) => QuotaCache::update_account(data, "claude:default", |prev| {
                    quota_from_claude_limits(prev, limits, now)
                }),
                None => mark_failed_attempt(data, "claude:default", now),
            },
            RefreshTarget::Antigravity { bin } => match query_antigravity_limits(&bin, timeout) {
                Some(limits) => QuotaCache::update_account(data, "program:agy", |prev| {
                    quota_from_antigravity_limits(prev, limits, now)
                }),
                None => mark_failed_attempt(data, "program:agy", now),
            },
        }
    };
    let Some(q) = quota else {
        return Vec::new();
    };
    let active_limits: Vec<Limit> = q
        .windows
        .iter()
        .filter(|w| !w.is_expired(now))
        .map(|w| Limit {
            name: w.label.clone(),
            model: w.model.clone(),
            used_percent: w.used_percent,
            resets_at: w.resets_at.map(|at| plan_usage::format_reset(now, at, utc_offset_secs)),
            resets_at_epoch: w.resets_at,
            account_key: Some(q.key.clone()),
            program: Some(q.program.clone()),
        })
        .collect();
    meter.set_limits(active_limits);
    QuotaCache::check_and_save_warnings(data, &q.key, &q.program, &q.windows, now, utc_offset_secs)
}

fn resolve_key(data: &Path, lane: &ConfiguredLane) -> Option<String> {
    match lane.key_spec.as_ref().map(|spec| &spec.source) {
        // A Google key file or service account is never sent to another service for its balance.
        Some(LaneKeySource::KeyFile(_) | LaneKeySource::CredentialsFile(_)) => None,
        Some(LaneKeySource::EnvVar(name)) => crate::env_or_secret(data, name.as_str()),
        Some(LaneKeySource::Vault(slot)) => crate::base::CliVault::open(data)
            .get(eva_plugins::VAULT_SERVICE, slot)
            .ok()
            .flatten()
            .filter(|v| !v.trim().is_empty()),
        Some(LaneKeySource::InlinePresent) | None => {
            (!lane.reach.inline_key.trim().is_empty()).then(|| lane.reach.inline_key.clone())
        }
    }
}

fn display_service_name(url: &str, fallback: &str) -> String {
    let lower = url.to_ascii_lowercase();
    for svc in sign_ins::SERVICES.iter().chain(sign_ins::WITH_CARE.iter()) {
        if lower.starts_with(svc.address.trim_end_matches('/')) {
            return svc.name.to_string();
        }
    }
    if let Some(named) = eva_router::service_name(url) {
        if !named.is_empty() {
            return named.to_string();
        }
    }
    if !fallback.is_empty() {
        fallback.to_string()
    } else {
        url.to_string()
    }
}

/// Render a quota bar using `█`/`░` (or `#`/`-` for ASCII signs).
#[cfg(test)]
pub(crate) fn quota_bar(used_percent: f64, width: usize, signs: Signs) -> String {
    let cells = width.max(4);
    let filled = ((used_percent.clamp(0.0, 100.0) / 100.0) * cells as f64).round() as usize;
    let filled = filled.min(cells);
    let (on, off) = match signs {
        Signs::Full => ("█", "░"),
        Signs::Ascii => ("#", "-"),
    };
    format!("{}{}", on.repeat(filled), off.repeat(cells - filled))
}

fn window_display_name(win: &QuotaWindow) -> String {
    match &win.model {
        Some(model) => format!("{model} · {}", win.label),
        None => win.label.clone(),
    }
}

fn window_reset_text(win: &QuotaWindow, now_epoch: u64, utc_offset_secs: i32) -> Option<String> {
    win.resets_at
        .map(|at| plan_usage::format_reset(now_epoch, at, utc_offset_secs))
}

/// Format one quota window row as plain text (used for `Motion::Words` and unit assertions).
#[cfg(test)]
pub(crate) fn format_window_line(
    win: &QuotaWindow,
    label_width: usize,
    bar_width: usize,
    now_epoch: u64,
    utc_offset_secs: i32,
    signs: Signs,
    words_mode: bool,
) -> String {
    let effective = win.effective_percent(now_epoch);
    let pct = effective.round() as u64;
    let reset = window_reset_text(win, now_epoch, utc_offset_secs)
        .map(|r| format!(" · {r}"))
        .unwrap_or_default();
    let name = window_display_name(win);
    if words_mode {
        return format!("  {name}: {pct} % used{reset}");
    }
    let padded = eva_tui::pad(&eva_tui::clip(&name, label_width), label_width);
    if bar_width >= 4 {
        let bar = quota_bar(effective, bar_width, signs);
        format!("  {padded}  {bar} {pct:>2} %{reset}")
    } else {
        format!("  {padded}  {pct:>2} %{reset}")
    }
}

/// Compute shared column widths across all accounts so names, bars, percentages, and reset times
/// line up cleanly under each other at 80 and 120 columns without cutting anything.
fn plan_columns(
    plans: &[AccountQuota],
    cols: usize,
    now_epoch: u64,
    utc_offset_secs: i32,
) -> (usize, usize, usize) {
    let max_reset_w = plans
        .iter()
        .flat_map(|a| &a.windows)
        .filter_map(|w| window_reset_text(w, now_epoch, utc_offset_secs))
        .map(|r| eva_tui::width(" · ") + eva_tui::width(&r))
        .max()
        .unwrap_or(0);
    let pct_digits = if plans
        .iter()
        .flat_map(|a| &a.windows)
        .any(|w| w.effective_percent(now_epoch).round() as u64 >= 100)
    {
        3
    } else {
        2
    };
    let max_label_w = plans
        .iter()
        .flat_map(|a| {
            a.windows
                .iter()
                .map(window_display_name)
                .chain(a.credits.as_ref().map(|_| "Credits".to_string()))
        })
        .map(|name| eva_tui::width(&name))
        .max()
        .unwrap_or(7)
        .max(7);

    let tail_without_bar = 2 + 2 + pct_digits + 2 + max_reset_w;
    let ideal_bar = if cols >= 96 { 10 } else if cols >= 64 { 6 } else if cols >= 50 { 4 } else { 0 };
    let bar_w = [ideal_bar, 6, 4]
        .into_iter()
        .find(|&b| b >= 4 && cols >= tail_without_bar + max_label_w + b + 1)
        .unwrap_or(0);
    let fixed = 2 + 2 + if bar_w >= 4 { bar_w + 1 } else { 0 } + pct_digits + 2 + max_reset_w;
    let label_w = max_label_w.min(cols.saturating_sub(fixed).max(7));
    (label_w, bar_w, pct_digits)
}

fn account_header_line(
    account: &AccountQuota,
    now_epoch: u64,
    utc_offset_secs: i32,
    cols: usize,
) -> Line {
    let mut line = Line::new().with(Role::Text, &account.program);
    let mut extra = Vec::new();
    if let Some(acc) = &account.account {
        if !acc.is_empty() {
            extra.push(acc.clone());
        }
    }
    if let Some(plan) = &account.plan {
        if !plan.is_empty() {
            extra.push(plan.clone());
        }
    }
    if account.fetched_at > 0 && (account.stale || now_epoch.saturating_sub(account.fetched_at) >= 60) {
        extra.push(format!("as of {}", plan_usage::format_clock(account.fetched_at, utc_offset_secs)));
    }
    for part in extra {
        line = line.with(Role::Faint, " · ").with(Role::Dim, &part);
    }
    line.clip(cols)
}

fn window_line(
    win: &QuotaWindow,
    label_w: usize,
    bar_w: usize,
    pct_digits: usize,
    now_epoch: u64,
    utc_offset_secs: i32,
    signs: Signs,
    words_mode: bool,
    cols: usize,
) -> Line {
    let expired = win.is_expired(now_epoch);
    let effective = win.effective_percent(now_epoch);
    let pct = effective.round() as u64;
    let reset = window_reset_text(win, now_epoch, utc_offset_secs);
    let name = window_display_name(win);

    if words_mode {
        let mut line = Line::new();
        let text_role = if expired {
            Role::Dim
        } else if effective >= 95.0 {
            Role::Bad
        } else if effective >= 80.0 {
            Role::Warn
        } else {
            Role::Text
        };
        line = line.with(text_role, &format!("  {name}: {pct} % used"));
        if let Some(r) = reset {
            line = line.with(Role::Dim, &format!(" · {r}"));
        }
        return line;
    }

    let pct_role = if expired {
        Role::Dim
    } else if effective >= 95.0 {
        Role::Bad
    } else if effective >= 80.0 {
        Role::Warn
    } else {
        Role::Text
    };
    let bar_role = if expired {
        Role::Faint
    } else if effective >= 95.0 {
        Role::Bad
    } else if effective >= 80.0 {
        Role::Warn
    } else {
        Role::Accent
    };
    let label_role = if expired { Role::Dim } else { Role::Text };
    let padded = eva_tui::pad(&eva_tui::clip(&name, label_w), label_w);
    let mut line = Line::new().with(label_role, &format!("  {padded}  "));
    if bar_w >= 4 {
        let filled = ((effective.clamp(0.0, 100.0) / 100.0) * bar_w as f64).round() as usize;
        let filled = filled.min(bar_w);
        let (on, off) = match signs {
            Signs::Full => ("█", "░"),
            Signs::Ascii => ("#", "-"),
        };
        if filled > 0 {
            line = line.with(bar_role, &on.repeat(filled));
        }
        if bar_w > filled {
            line = line.with(Role::Faint, &off.repeat(bar_w - filled));
        }
        line = line.with(pct_role, &format!(" {pct:>width$} %", width = pct_digits));
    } else {
        line = line.with(pct_role, &format!("{pct:>width$} %", width = pct_digits));
    }
    if let Some(r) = reset {
        line = line.with(Role::Faint, " · ").with(Role::Dim, &r);
    }
    line.clip(cols)
}

fn silent_account_lines(account: &AccountQuota, cols: usize) -> Vec<Line> {
    let clean = |s: &str| eva_tui::clean(s).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut parts: Vec<String> = [Some(account.program.as_str()), account.account.as_deref(), account.plan.as_deref()]
        .into_iter().flatten().map(clean).filter(|s| !s.is_empty()).collect();
    let note = account.unavailable_note.as_deref().map(clean).filter(|s| !s.is_empty());
    let note = note.unwrap_or_else(|| if parts.len() == 1 { format!("{} does not say how much is left", parts[0]) } else { "does not say how much is left".into() });
    if parts.len() == 1 && note.strip_prefix(parts[0].as_str()).is_some_and(|r| r.is_empty() || r.starts_with(' ')) {
        parts.clear();
    }
    parts.extend(note.split(" · ").map(str::trim).filter(|s| !s.is_empty()).map(String::from));
    let (limit, mut out) = (cols.max(1), Vec::<String>::new());
    for clause in parts {
        if let Some(cur) = out.last_mut().filter(|c| eva_tui::width(c.as_str()) + 3 + eva_tui::width(&clause) <= limit) {
            cur.push_str(" · ");
            cur.push_str(&clause);
            continue;
        }
        let mut row = String::new();
        for word in clause.split_whitespace() {
            let fits = !row.is_empty() && eva_tui::width(&row) + 1 + eva_tui::width(word) <= limit;
            if !fits && !row.is_empty() { out.push(std::mem::take(&mut row)); }
            row.push_str(if fits { " " } else if out.is_empty() { "" } else { "  " });
            row.push_str(word);
        }
        if !row.is_empty() { out.push(row); }
    }
    out.into_iter().map(|row| Line::new().with(Role::Dim, &row)).collect()
}

/// Build the styled [`Line`] rows for `"Your plans"` using theme [`Role`]s only.
pub(crate) fn plans_lines(
    plans: &[AccountQuota],
    cols: usize,
    now_epoch: u64,
    utc_offset_secs: i32,
    signs: Signs,
    words_mode: bool,
    updating: bool,
) -> Vec<Line> {
    let mut rows = Vec::new();
    let heading = if updating {
        Line::new().with(Role::Strong, "Your plans").with(Role::Dim, " · updating…")
    } else {
        Line::new().with(Role::Strong, "Your plans")
    };
    rows.push(heading);
    if plans.is_empty() {
        let msg = if updating {
            "Checking signed-in plans and API keys…"
        } else {
            "No signed-in plans or API keys found. Use /login to sign in."
        };
        rows.push(Line::new().with(Role::Dim, &eva_tui::clip(msg, cols)));
        return rows;
    }

    let (label_w, bar_w, pct_digits) = plan_columns(plans, cols, now_epoch, utc_offset_secs);
    let mut active_count = 0usize;
    let mut silent_accounts = Vec::new();

    for account in plans {
        if is_silent_single_line(account) {
            silent_accounts.push(account);
            continue;
        }
        if active_count > 0 {
            rows.push(Line::new());
        }
        active_count += 1;
        rows.push(account_header_line(account, now_epoch, utc_offset_secs, cols));
        if is_checking(account) {
            rows.push(Line::new().with(Role::Dim, &eva_tui::clip("  checking…", cols)));
            continue;
        }
        for win in &account.windows {
            rows.push(window_line(
                win,
                label_w,
                bar_w,
                pct_digits,
                now_epoch,
                utc_offset_secs,
                signs,
                words_mode,
                cols,
            ));
        }
        if let Some(credits) = &account.credits {
            let text = credits_words(credits);
            if !text.is_empty() {
                if words_mode {
                    rows.push(Line::new().with(Role::Dim, &format!("  Credits: {text}")));
                } else {
                    let padded = eva_tui::pad("Credits", label_w);
                    let full = format!("  {padded}  {text}");
                    if eva_tui::width(&full) <= cols {
                        rows.push(
                            Line::new()
                                .with(Role::Dim, &format!("  {padded}  "))
                                .with(Role::Text, &text),
                        );
                    } else {
                        rows.push(
                            Line::new()
                                .with(Role::Dim, "  Credits  ")
                                .with(Role::Text, &text)
                                .clip(cols),
                        );
                    }
                }
            }
        }
    }

    if !silent_accounts.is_empty() {
        if active_count > 0 {
            rows.push(Line::new());
        }
        for account in silent_accounts {
            rows.extend(silent_account_lines(account, cols));
        }
    }

    rows
}

/// Render `"Your plans"` onto a TUI [`Screen`] synchronously (used by tests and non-live callers).
#[cfg(test)]
pub(crate) fn render_plans_screen<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    plans: &[AccountQuota],
    now_epoch: u64,
    utc_offset_secs: i32,
) -> io::Result<()> {
    let cols = screen.columns();
    let signs = screen.paint().signs();
    let words_mode = screen.words();
    let rows = plans_lines(plans, cols, now_epoch, utc_offset_secs, signs, words_mode, false);
    screen.rows(rows)
}

/// Show what is already known at once (with `"as of HH:MM"`), then update the plan rows in place
/// on the same screen as parallel polls arrive.
pub(crate) fn render_plans_live<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    mut plans: Vec<AccountQuota>,
    updates: Option<mpsc::Receiver<PollUpdate>>,
    now_epoch: u64,
    utc_offset_secs: i32,
    max_wait: Duration,
) -> io::Result<Vec<AccountQuota>> {
    let signs = screen.paint().signs();
    let words_mode = screen.words();

    let Some(rx) = updates else {
        finalize_checking(&mut plans);
        let cols = screen.columns();
        let rows = plans_lines(&plans, cols, now_epoch, utc_offset_secs, signs, words_mode, false);
        screen.rows(rows)?;
        return Ok(plans);
    };

    if words_mode {
        let deadline = Instant::now() + max_wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match rx.recv_timeout(left) {
                Ok(update) => apply_poll_update(&mut plans, update, now_epoch),
                Err(mpsc::RecvTimeoutError::Disconnected) | Err(mpsc::RecvTimeoutError::Timeout) => {
                    break;
                }
            }
        }
        finalize_checking(&mut plans);
        let cols = screen.columns();
        let rows = plans_lines(&plans, cols, now_epoch, utc_offset_secs, signs, true, false);
        screen.rows(rows)?;
        return Ok(plans);
    }

    // Visual terminal: show cached rows at once above the input and update in place as answers arrive.
    let set_head = |screen: &mut Screen<K, W>, snapshot: &[AccountQuota], updating: bool| {
        let snapshot = snapshot.to_vec();
        screen.head(move |columns, _| {
            let cols = columns.saturating_sub(1).clamp(8, 110);
            plans_lines(&snapshot, cols, now_epoch, utc_offset_secs, signs, false, updating)
        });
    };

    set_head(screen, &plans, true);
    screen.frame()?;

    let mut typed = None;
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(Duration::from_millis(40))) {
            Ok(update) => {
                apply_poll_update(&mut plans, update, now_epoch);
                let mut done = false;
                loop {
                    match rx.try_recv() {
                        Ok(more) => apply_poll_update(&mut plans, more, now_epoch),
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            done = true;
                            break;
                        }
                    }
                }
                set_head(screen, &plans, !done);
                screen.frame()?;
                if done {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        match screen.poll(Duration::from_millis(10), false)? {
            Some(Action::Escape | Action::Interrupt | Action::Leave) => break,
            // Sent before all numbers were there: the numbers end, and the line stands in the input again.
            Some(Action::Submit(message)) => {
                typed = Some(message);
                break;
            }
            _ => {}
        }
    }

    finalize_checking(&mut plans);
    set_head(screen, &plans, false);
    screen.close_head()?;
    if let Some(message) = typed {
        screen.editor().give_back([message]);
    }
    Ok(plans)
}

/// Entry point used by `/usage` in interactive chat: shows cached plans at once and updates rows
/// on the same screen as parallel polls return.
pub(crate) fn render_usage_plans_live<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    data: &Path,
) -> io::Result<Vec<AccountQuota>> {
    let now = plan_usage::now_epoch();
    let offset = local_utc_offset_secs();
    let (initial, jobs) = discover_plan_targets(data, now);
    let updates = (!jobs.is_empty())
        .then(|| start_plan_polls(data.to_path_buf(), jobs, now, LIMITS_TIMEOUT));
    // Shorter than in the shell: a question of a running answer waits behind this.
    render_plans_live(screen, initial, updates, now, offset, Duration::from_secs(8))
}

fn chatgpt_base_label(id: &str, plans: &[AccountQuota]) -> Option<String> {
    let raw = plans.iter().find_map(|q| {
        if q.key.strip_prefix("chatgpt:") == Some(id) { q.account.as_deref() } else { None }
    })?;
    let cleaned = eva_tui::clean(raw).replace('\n', " ");
    let short = plan_usage::shorten_email(&cleaned);
    let short = short.trim();
    if short.is_empty() {
        None
    } else if short == "ChatGPT" || short.starts_with("ChatGPT ") {
        Some(short.to_string())
    } else {
        Some(format!("ChatGPT · {short}"))
    }
}

fn short_tag<'a>(id: &'a str, peers: &BTreeSet<&str>) -> &'a str {
    for len in [4, 6, 8, 12] {
        let suffix = &id[id.len().saturating_sub(len)..];
        if peers.iter().filter(|other| other.ends_with(suffix)).count() <= 1 {
            return suffix;
        }
    }
    id
}

/// Human-readable display labels for Eva's own ChatGPT sign-ins (`cg_<id>`), derived solely from
/// already-known `plans` (no credential reads, processes or polling). Unknown or colliding masked
/// labels get a stable, privacy-preserving short tag so distinct accounts never collapse into one.
pub(crate) fn ledger_account_labels(
    plans: &[AccountQuota],
    by_model: &[LedgerRow],
    by_account: &[AccountLedgerTotal],
) -> BTreeMap<String, String> {
    let mut ids: BTreeSet<&str> = plans
        .iter()
        .filter_map(|q| q.key.strip_prefix("chatgpt:"))
        .filter(|s| s.len() == 12 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .collect();
    let accts = by_model.iter().map(|r| r.account.as_str()).chain(by_account.iter().map(|r| r.account.as_str()));
    ids.extend(accts.filter_map(eva_turns::plan::id));

    let mut by_base = BTreeMap::<String, BTreeSet<&str>>::new();
    let mut unknown = BTreeSet::<&str>::new();
    let bases: Vec<(&str, Option<String>)> = ids.iter().map(|&id| {
        let base = chatgpt_base_label(id, plans);
        match &base {
            Some(label) => { by_base.entry(label.clone()).or_default().insert(id); }
            None => { unknown.insert(id); }
        }
        (id, base)
    }).collect();
    bases.into_iter().map(|(id, base)| {
        let display = match base {
            Some(label) if by_base[label.as_str()].len() > 1 => format!("{label} #{}", short_tag(id, &by_base[label.as_str()])),
            Some(label) => label,
            None => format!("ChatGPT #{}", short_tag(id, &unknown)),
        };
        (eva_turns::plan::name(id), display)
    }).collect()
}

fn ledger_row_lines(left: &str, right: &str, cols: usize, role: Role) -> Vec<Line> {
    let one = Line::new().with(role, &format!("  {left} · {right}"));
    if one.width() <= cols {
        return vec![one];
    }
    vec![Line::new().with(role, &format!("  {left}")).clip(cols), Line::new().with(role, &format!("    {right}")).clip(cols)]
}

/// Build styled ledger [`Line`] rows shared by `eva usage` and `/usage`.
pub(crate) fn ledger_lines(
    days: u64,
    plans: &[AccountQuota],
    by_model: &[LedgerRow],
    by_account: &[AccountLedgerTotal],
    cols: usize,
    max_models: Option<usize>,
    account_heading: &str,
) -> Vec<Line> {
    let labels = ledger_account_labels(plans, by_model, by_account);
    let mut rows = Vec::new();
    if !by_model.is_empty() {
        rows.push(Line::new().with(Role::Strong, &format!("Last {days} days by model")).clip(cols));
        for row in by_model.iter().take(max_models.unwrap_or(usize::MAX)) {
            let acct = labels.get(&row.account).map_or(row.account.as_str(), String::as_str);
            let worth = format_ledger_worth(&row.kind, row.dollars, row.unknown_price);
            let right = format!("{} tokens · {worth}", count(row.read + row.reused + row.written));
            rows.extend(ledger_row_lines(&format!("{} ({acct})", row.model), &right, cols, Role::Text));
        }
    }
    if !by_account.is_empty() {
        if !rows.is_empty() {
            rows.push(Line::new());
        }
        rows.push(Line::new().with(Role::Strong, account_heading).clip(cols));
        for row in by_account {
            let acct = labels.get(&row.account).map_or(row.account.as_str(), String::as_str);
            let worth = format_ledger_worth(&row.kind, row.dollars, row.unknown_price);
            let right = format!("{} tokens · {worth}", count(row.read + row.reused + row.written));
            rows.extend(ledger_row_lines(acct, &right, cols, Role::Dim));
        }
    }
    rows
}

/// Render per-model and per-account ledger rows onto a TUI [`Screen`] (for `/usage`).
pub(crate) fn render_ledger_screen<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    days: u64,
    plans: &[AccountQuota],
    by_model: &[LedgerRow],
    by_account: &[AccountLedgerTotal],
) -> io::Result<()> {
    if by_model.is_empty() && by_account.is_empty() {
        return Ok(());
    }
    screen.gap()?;
    let cols = screen.columns();
    let heading = format!("Totals by account ({days} days, free / plan / paid apart)");
    screen.rows(ledger_lines(days, plans, by_model, by_account, cols, Some(12), &heading))
}

fn credits_words(c: &plan_usage::QuotaCredits) -> String {
    if c.unlimited {
        return "unlimited".into();
    }
    let mut parts = Vec::new();
    if let Some(b) = &c.balance {
        parts.push(b.clone());
    }
    if let Some(u) = &c.used {
        parts.push(u.clone());
    }
    if let Some(l) = &c.limit {
        parts.push(l.clone());
    }
    parts.join(" · ")
}

/// Entry point for `eva usage [--days N] [--json]`.
pub(crate) fn run_usage(args: &UsageArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    if args.days == 0 || args.days > 90 {
        return crate::emit_error(
            "Choose between 1 and 90 days (for example --days 7, --days 30 or --days 90).",
            json,
            2,
        );
    }
    let data = eva_data_dir();
    eva_turns::keep_facts_in(&data);
    let plans = collect_plans_within(&data, USAGE_WAIT_CAP);
    let (by_model, by_account) = counted::query_ledger(&data, args.days);
    let totals = compute_totals(&by_account);

    if json {
        return print_json(&JsonUsage {
            days: args.days,
            plans,
            by_model,
            by_account,
            totals,
        });
    }

    let now = plan_usage::now_epoch();
    let offset = local_utc_offset_secs();
    let lookup = |name: &str| std::env::var(name).ok();
    let at_tty = std::io::IsTerminal::is_terminal(&io::stdout());
    let paint = Paint::simple(at_tty);
    let signs = Signs::known(lookup);
    let words_mode = eva_tui::decide(eva_tui::Wish::default(), lookup, at_tty, false).0
        == eva_tui::Motion::Words;
    let cols = crossterm::terminal::size()
        .map(|(w, _)| usize::from(w).saturating_sub(1).clamp(40, 120))
        .unwrap_or(80);
    let _ = style;

    for line in plans_lines(&plans, cols, now, offset, signs, words_mode, false) {
        out_line(&line.paint(paint))?;
    }

    out_line("")?;
    if by_model.is_empty() && by_account.is_empty() {
        out_line(&paint.bold(&format!("Last {} days by model", args.days)))?;
        out_line(&paint.dim("No tokens were counted in this period."))?;
    } else {
        for line in ledger_lines(args.days, &plans, &by_model, &by_account, cols, None, "Totals by account") {
            out_line(&line.paint(paint))?;
        }
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_programs::probe::CachedProgram;
    use eva_tui::testing::{Paper, Script};

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn turn_conversation_ledger_and_status_spend_keep_plan_worth_and_paid_apart() {
        let plan_only = Spend { plan_used: true, plan_worth: Some(1.12), ..Spend::default() };
        assert_eq!(format_turn_spend(&plan_only), "worth $1.12, in your plan");
        assert_eq!(format_status_spend(&plan_only), "worth $1.12, in plan");
        assert_eq!(
            format_ledger_worth("plan", Some(1.12), false),
            "worth $1.12, in your plan"
        );
        let plan_cost_gauges = Gauges {
            cost: Some(eva_turns::gauges::Cost { kind: CostKind::Plan, dollars: 1.12 }),
            ..Gauges::default()
        };
        assert_eq!(format_conversation_cost(&plan_cost_gauges), "worth $1.12, in your plan");

        let paid_only = Spend { paid_used: true, paid: Some(0.55), ..Spend::default() };
        assert_eq!(format_turn_spend(&paid_only), "$0.55");
        assert_eq!(format_status_spend(&paid_only), "$0.55");

        let free_only = Spend { free: true, ..Spend::default() };
        assert_eq!(format_turn_spend(&free_only), "free");
        assert_eq!(format_status_spend(&free_only), "free");

        let unknown_paid = Spend { paid_used: true, paid_unknown: true, ..Spend::default() };
        assert_eq!(format_turn_spend(&unknown_paid), "price not known");
        assert_eq!(format_status_spend(&unknown_paid), "price not known");

        // Mixed paid + plan: NEVER added together ($0.12 + $0.55 != $0.67).
        let mixed = Spend {
            paid_used: true,
            paid: Some(0.12),
            plan_used: true,
            plan_worth: Some(0.55),
            ..Spend::default()
        };
        let turn = format_turn_spend(&mixed);
        assert!(turn.contains("$0.12") && turn.contains("worth $0.55, in your plan") && !turn.contains("0.67"), "{turn}");
        let status = format_status_spend(&mixed);
        assert!(status.contains("$0.12") && status.contains("worth $0.55, in plan") && !status.contains("0.67"), "{status}");

        // Switching away from free drops "free" in /usage conversation cost while keeping paid/plan worth.
        let free_to_unknown = Gauges {
            cost: None,
            cost_unknown: true,
            spend: Spend { free: true, ..Spend::default() },
            ..Gauges::default()
        };
        assert_eq!(format_conversation_cost(&free_to_unknown), "");
        let free_to_plan = Gauges {
            cost: Some(eva_turns::gauges::Cost { kind: CostKind::Plan, dollars: 0.0 }),
            spend: Spend { free: true, ..Spend::default() },
            ..Gauges::default()
        };
        assert_eq!(format_conversation_cost(&free_to_plan), "in your plan");
        let paid_and_plan_gauges = Gauges {
            cost: Some(eva_turns::gauges::Cost { kind: CostKind::Price, dollars: 0.12 }),
            spend: mixed,
            ..Gauges::default()
        };
        assert_eq!(
            format_conversation_cost(&paid_and_plan_gauges),
            "$0.12 · worth $0.55, in your plan"
        );
    }

    #[test]
    fn four_accounts_align_cleanly_at_80_and_120_columns_with_nothing_cut_and_words_mode() {
        let now = plan_usage::parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let reset_same_day = plan_usage::parse_iso_epoch("2026-12-26T14:20:00Z").unwrap();
        let reset_tuesday = plan_usage::parse_iso_epoch("2026-12-29T10:00:00Z").unwrap();
        let plans = vec![
            AccountQuota {
                key: "codex:default".into(),
                program: "Codex".into(),
                account: Some("j…@example.com".into()),
                plan: Some("Plus".into()),
                windows: vec![
                    QuotaWindow { label: "5 hours".into(), model: None, used_percent: 34.0, resets_at: Some(reset_same_day) },
                    QuotaWindow { label: "week".into(), model: None, used_percent: 74.0, resets_at: Some(reset_tuesday) },
                    QuotaWindow { label: "5 hours".into(), model: Some("GPT-5.3 Codex Spark".into()), used_percent: 12.0, resets_at: Some(reset_same_day) },
                ],
                credits: Some(QuotaCredits { balance: Some("120 credits left".into()), ..Default::default() }),
                unavailable_note: None,
                fetched_at: now - 300,
                last_tried_at: now,
                stale: true,
            },
            AccountQuota {
                key: "claude:default".into(),
                program: "Claude Code".into(),
                account: Some("a…@example.com".into()),
                plan: Some("Max".into()),
                windows: vec![
                    QuotaWindow { label: "5 hours".into(), model: None, used_percent: 20.0, resets_at: Some(reset_same_day) },
                    QuotaWindow { label: "week".into(), model: None, used_percent: 76.0, resets_at: Some(reset_tuesday) },
                    QuotaWindow { label: "week".into(), model: Some("Fable".into()), used_percent: 0.0, resets_at: Some(reset_tuesday) },
                ],
                credits: None,
                unavailable_note: None,
                fetched_at: now,
                last_tried_at: now,
                stale: false,
            },
            AccountQuota {
                key: "program:agy".into(),
                program: "Antigravity".into(),
                account: None,
                plan: None,
                windows: vec![
                    QuotaWindow { label: "5 hours".into(), model: Some("Gemini Models".into()), used_percent: 38.0, resets_at: Some(reset_same_day) },
                    QuotaWindow { label: "week".into(), model: Some("Gemini Models".into()), used_percent: 62.0, resets_at: Some(reset_tuesday) },
                    QuotaWindow { label: "5 hours".into(), model: Some("Claude and GPT models".into()), used_percent: 12.0, resets_at: Some(reset_same_day) },
                    QuotaWindow { label: "week".into(), model: Some("Claude and GPT models".into()), used_percent: 50.0, resets_at: Some(reset_tuesday) },
                ],
                credits: None,
                unavailable_note: None,
                fetched_at: now,
                last_tried_at: now,
                stale: false,
            },
            AccountQuota {
                key: "key:https://openrouter.ai/api/v1".into(),
                program: "OpenRouter".into(),
                account: Some("work-key".into()),
                plan: None,
                windows: vec![
                    QuotaWindow { label: "key limit".into(), model: None, used_percent: 38.0, resets_at: None },
                ],
                credits: Some(QuotaCredits { balance: Some("$34.75 left".into()), ..Default::default() }),
                unavailable_note: None,
                fetched_at: now,
                last_tried_at: now,
                stale: false,
            },
            AccountQuota::unavailable("program:opencode", "OpenCode", None, None, now),
            AccountQuota::unavailable("program:copilot", "GitHub Copilot", None, None, now),
        ];

        for (w, h) in [(80usize, 30usize), (120usize, 30usize)] {
            let paper = Paper::default();
            let mut screen = Screen::new(Script::new().sized(w, h), paper.clone(), Paint::PLAIN, eva_tui::Editor::default());
            render_plans_screen(&mut screen, &plans, now, 0).unwrap();
            let lines = eva_tui::testing::show(paper.text().as_bytes(), w);
            let out = lines.join("\n");
            assert!(out.contains("Your plans"), "{out}");
            assert!(out.contains("Codex · j…@example.com · Plus · as of 11:55"), "{out}");
            assert!(out.contains("76 % · new on Tuesday 10:00"), "{out}");
            assert!(out.contains("120 credits left"), "{out}");
            assert!(out.contains("Gemini Models · 5 hours"), "{out}");
            assert!(out.contains("Claude and GPT models · week"), "{out}");
            // Silent programs: one dim line each (no duplicate header line).
            assert!(out.contains("OpenCode does not say how much is left"), "{out}");
            assert!(out.contains("GitHub Copilot does not say how much is left"), "{out}");
            assert_eq!(out.matches("OpenCode").count(), 1, "{out}");
            assert_eq!(out.matches("GitHub Copilot").count(), 1, "{out}");

            // Every bar starts at the exact same display column across all 4 accounts, and nothing is cut.
            let mut bar_cols = BTreeSet::new();
            let mut reset_cols = BTreeSet::new();
            for line in &lines {
                assert!(eva_tui::width(line) <= w, "line too wide at {w}: {line:?}");
                if !line.contains('@') {
                    assert!(!line.contains('…'), "line cut at {w}: {line:?}");
                }
                if let Some(pos) = line.find(['█', '░']) {
                    bar_cols.insert(eva_tui::width(&line[..pos]));
                }
                if let Some(pos) = line.find(" · new ") {
                    reset_cols.insert(eva_tui::width(&line[..pos]));
                }
            }
            assert_eq!(bar_cols.len(), 1, "bars must align in one column at {w}:\n{out}");
            assert_eq!(reset_cols.len(), 1, "times must align in one column at {w}:\n{out}");

            // One empty row between accounts.
            let idx_claude = lines.iter().position(|l| l.starts_with("Claude Code")).unwrap();
            assert!(lines[idx_claude - 1].is_empty(), "need blank row before Claude Code:\n{out}");
            let idx_agy = lines.iter().position(|l| l.starts_with("Antigravity")).unwrap();
            assert!(lines[idx_agy - 1].is_empty(), "need blank row before Antigravity:\n{out}");
            let idx_or = lines.iter().position(|l| l.starts_with("OpenRouter")).unwrap();
            assert!(lines[idx_or - 1].is_empty(), "need blank row before OpenRouter:\n{out}");
        }

        // Motion::Words mode (plain sentences, no block bars).
        let line = format_window_line(&plans[0].windows[0], 7, 6, now, 0, Signs::Ascii, true);
        assert_eq!(line, "  5 hours: 34 % used · new at 14:20");
        assert!(!line.contains('█') && !line.contains('#'));
    }

    #[test]
    fn expired_window_is_never_shown_as_used_up() {
        let now = plan_usage::parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let past = now - 600;
        let plans = vec![AccountQuota {
            key: "claude:default".into(),
            program: "Claude Code".into(),
            windows: vec![QuotaWindow {
                label: "5 hours".into(),
                model: None,
                used_percent: 98.0,
                resets_at: Some(past),
            }],
            fetched_at: now - 1_200,
            last_tried_at: now,
            stale: true,
            ..AccountQuota::default()
        }];
        let lines = plans_lines(&plans, 80, now, 0, Signs::Full, false, false);
        let text = lines.iter().map(Line::plain).collect::<Vec<_>>().join("\n");
        assert!(!text.contains("98 %"), "expired window must not show as 98%:\n{text}");
        assert!(text.contains(" 0 %"), "expired window shows 0%:\n{text}");
        assert!(!text.contains('█'), "expired bar must be empty:\n{text}");
    }

    #[test]
    fn live_usage_shows_cached_immediately_then_updates_in_place() {
        let now = plan_usage::parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let reset = plan_usage::parse_iso_epoch("2026-12-26T14:20:00Z").unwrap();
        let cached = vec![AccountQuota {
            key: "claude:default".into(),
            program: "Claude Code".into(),
            windows: vec![QuotaWindow {
                label: "5 hours".into(),
                model: None,
                used_percent: 20.0,
                resets_at: Some(reset),
            }],
            fetched_at: now - 300,
            last_tried_at: now - 300,
            stale: true,
            ..AccountQuota::default()
        }];
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            let _ = tx.send(PollUpdate::Updated(AccountQuota {
                key: "claude:default".into(),
                program: "Claude Code".into(),
                windows: vec![QuotaWindow {
                    label: "5 hours".into(),
                    model: None,
                    used_percent: 45.0,
                    resets_at: Some(reset),
                }],
                fetched_at: now,
                last_tried_at: now,
                stale: false,
                ..AccountQuota::default()
            }));
        });
        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, eva_tui::Editor::default());
        let final_plans = render_plans_live(&mut screen, cached, Some(rx), now, 0, Duration::from_secs(2)).unwrap();
        assert!((final_plans[0].windows[0].used_percent - 45.0).abs() < 1e-6);
        let raw = paper.text();
        // Raw terminal output proves the cached snapshot ("as of 11:55", "20 %") rendered first...
        assert!(raw.contains("as of 11:55") && raw.contains("20 %"), "{raw}");
        // ...and the final visible terminal screen has ONLY the updated "45 %", never duplicating Claude Code!
        let shown = eva_tui::testing::show(raw.as_bytes(), 80).join("\n");
        assert!(shown.contains("45 %") && !shown.contains("20 %"), "{shown}");
        assert_eq!(shown.matches("Claude Code").count(), 1, "{shown}");
    }

    #[test]
    fn discovery_reuses_program_probe_cache_for_silent_agents() {
        let dir = tempfile::tempdir().unwrap();
        let fake_opencode = dir.path().join("opencode");
        let fake_copilot = dir.path().join("copilot");
        let fake_grok = dir.path().join("grok");
        std::fs::write(&fake_opencode, "").unwrap();
        std::fs::write(&fake_copilot, "").unwrap();
        std::fs::write(&fake_grok, "").unwrap();

        ProgramCache::save_one(
            dir.path(),
            Agent::Acp(eva_acp::Program::OpenCode),
            CachedProgram { bin: fake_opencode.clone(), sign_in: ProgramSignIn::Yes, ..Default::default() },
        );
        ProgramCache::save_one(
            dir.path(),
            Agent::Acp(eva_acp::Program::Copilot),
            CachedProgram { bin: fake_copilot.clone(), sign_in: ProgramSignIn::No, ..Default::default() },
        );
        ProgramCache::save_one(
            dir.path(),
            Agent::Acp(eva_acp::Program::Grok),
            CachedProgram { bin: fake_grok.clone(), sign_in: ProgramSignIn::Unclear, ..Default::default() },
        );

        let finder = |bin: &str| match bin {
            "opencode" => Some(fake_opencode.clone()),
            "copilot" => Some(fake_copilot.clone()),
            "grok" => Some(fake_grok.clone()),
            _ => None,
        };
        let (plans, jobs) = discover_plan_targets_with(dir.path(), 1_798_000_000, &finder);
        assert!(jobs.is_empty());
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].program, "OpenCode");
        assert!(plans[0].unavailable_note.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn parallel_polling_older_claude_fallback_and_background_refresh_work_with_stand_ins() {
        let dir = tempfile::tempdir().unwrap();
        let now = plan_usage::parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let reset = plan_usage::parse_iso_epoch("2026-12-26T14:20:00Z").unwrap();

        // Seed an earlier stream rate_limit_event for Claude Code, then query an older stand-in that returns error.
        let ev = serde_json::json!({
            "type": "rate_limit_event",
            "rate_limit_info": {"rateLimitType": "five_hour", "utilization": 0.41, "resetsAt": reset}
        });
        plan_usage::record_claude_rate_limit(dir.path(), &ev, now - 600);

        let old_claude = write_script(
            dir.path(),
            "claude",
            r#"
sleep 0.15
read -r l1
read -r l2
echo '{"type":"control_response","response":{"subtype":"success","request_id":"a1","response":{"account":{"email":"user@example.com","subscriptionType":"max"}}}}'
echo '{"type":"control_response","response":{"subtype":"error","request_id":"a2","error":"unsupported"}}'
"#,
        );
        let agy = write_script(
            dir.path(),
            "agy",
            r#"
sleep 0.15
echo '{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.15,"reset_time":"2026-12-26T14:20:00Z"}]},{"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":0.04,"reset_time":"2026-12-29T10:00:00Z"}]}]}}}'
"#,
        );

        let jobs = vec![
            PlanPollJob::Claude { key: "claude:default".into(), bin: old_claude.clone(), known_signed_in: true },
            PlanPollJob::Antigravity { key: "program:agy".into(), bin: agy.clone(), known_signed_in: true },
        ];
        let started = Instant::now();
        let rx = start_plan_polls(dir.path().to_path_buf(), jobs, now, Duration::from_secs(5));
        let mut plans = Vec::new();
        while let Ok(upd) = rx.recv() {
            apply_poll_update(&mut plans, upd, now);
        }
        // Both ran side by side (150ms each, so well under 1s).
        assert!(started.elapsed() < Duration::from_secs(2));
        let claude = plans.iter().find(|p| p.key == "claude:default").unwrap();
        // Older Claude Code error kept the stream window and its original fetched_at time!
        assert_eq!(claude.fetched_at, now - 600);
        assert!((claude.windows[0].used_percent - 41.0).abs() < 1e-6);
        assert_eq!(claude.account.as_deref(), Some("u…@example.com"));
        assert_eq!(claude.plan.as_deref(), Some("Max"));

        // Antigravity background refresh updates meter and emits 80%/95% warnings once across restarts.
        let meter = eva_turns::LiveMeter::default();
        let first_warnings = refresh_target_once(
            dir.path(),
            RefreshTarget::Antigravity { bin: agy.clone() },
            &meter,
            now + 10, // throttled by 60s, uses cached windows from poll above!
            0,
            Duration::from_secs(5),
        );
        assert_eq!(first_warnings.len(), 2, "{first_warnings:?}");
        assert!(first_warnings[0].contains("Antigravity (Gemini Models): 85 %"), "{first_warnings:?}");
        assert!(first_warnings[1].contains("Antigravity (Claude and GPT models): 96 %"), "{first_warnings:?}");
        assert_eq!(meter.now().limits.len(), 2);

        // Second call (even after "restart", i.e. fresh meter & reload from disk) does NOT repeat warnings.
        let meter2 = eva_turns::LiveMeter::default();
        let second_warnings = refresh_target_once(
            dir.path(),
            RefreshTarget::Antigravity { bin: agy },
            &meter2,
            now + 120,
            0,
            Duration::from_secs(5),
        );
        assert!(second_warnings.is_empty(), "{second_warnings:?}");
    }

    #[test]
    fn model_offer_shows_plan_worth_only_in_detail_row_and_keeps_key_price_in_column() {
        let plan_lane = eva_router::Lane {
            id: "chatgpt".into(),
            label: "GPT-5.4".into(),
            enabled: true,
            kind: eva_router::LaneKind::Codex { bin: "codex".into(), home: String::new(), model: "gpt-5.4".into() },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        };
        let plan_offer = crate::front::models::Offer::default().facts(&plan_lane);
        assert_eq!(plan_offer.price, "your plan");
        assert_eq!(plan_offer.detail, "your plan · worth $2.50 / $15 a million");

        let key_lane = eva_router::Lane {
            id: "openai".into(),
            label: "GPT-5.4".into(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: "https://api.openai.com/v1".into(),
                model: "gpt-5.4".into(),
                api_key: "sk-demo".into(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        };
        let key_offer = crate::front::models::Offer::default().facts(&key_lane);
        assert_eq!(key_offer.price, "$2.50 in, $15.00 out");
        assert!(key_offer.detail.is_empty());
    }

    #[test]
    fn exhausted_plan_offers_other_signed_in_accounts() {
        let dir = tempfile::tempdir().unwrap();
        crate::front::accounts::tests::save(
            dir.path(),
            serde_json::json!([
                {"id": "or-work", "label": "OpenRouter Work", "provider": "openrouter", "base_url": "https://openrouter.ai/api/v1", "model": "anthropic/claude-sonnet-4.6", "vault_slot": "lane:or-work", "enabled": true}
            ]),
            serde_json::json!([]),
        );
        let offered = crate::front::accounts::other_plan(dir.path(), "chatgpt").expect("offers other signed-in model");
        assert!(offered.contains("or-work") && offered.contains("/model"), "{offered}");
    }

    #[test]
    fn chatgpt_ledger_uses_shortened_quota_labels_keeps_json_ids_and_wraps_at_80_cols() {
        let dir = tempfile::tempdir().unwrap();
        counted::record_ledger(dir.path(), "cg_123456abcdef", "gpt-demo-large", "plan", 800, 100, 24, Some(0.01));
        counted::record_ledger(dir.path(), "cg_123456abcdef", "gpt-demo-unknown", "plan", 400, 0, 50, None);
        counted::record_ledger(dir.path(), "OpenRouter", "demo-paid-model", "paid", 5_000, 0, 1_000, Some(0.03));
        counted::record_ledger(dir.path(), "This computer", "demo-32b", "free", 8_000, 0, 500, Some(0.0));
        counted::record_ledger(dir.path(), "Custom", "mystery-model", "paid", 2_000, 0, 300, None);

        let (by_model, by_account) = counted::query_ledger(dir.path(), 7);
        let plans = vec![AccountQuota {
            key: "chatgpt:123456abcdef".into(),
            program: "ChatGPT".into(),
            account: Some("o…@example.com".into()),
            plan: Some("ChatGPT plan".into()),
            ..AccountQuota::default()
        }];

        // Storage and machine-readable JSON keep the raw cg_ ID unchanged.
        assert!(by_model.iter().any(|r| r.account == "cg_123456abcdef"));
        assert!(by_account.iter().any(|r| r.account == "cg_123456abcdef"));
        let json = serde_json::to_value(JsonUsage {
            days: 7,
            plans: plans.clone(),
            by_model: by_model.clone(),
            by_account: by_account.clone(),
            totals: compute_totals(&by_account),
        })
        .unwrap();
        assert!(json["by_model"].as_array().unwrap().iter().any(|r| r["account"] == "cg_123456abcdef"));
        assert!(json["by_account"].as_array().unwrap().iter().any(|r| r["account"] == "cg_123456abcdef"));

        // Shell output at 80 columns uses the shortened quota label, never shows cg_, and splits long rows
        // instead of truncating plan/paid/free/unknown price distinctions.
        let shell_lines = ledger_lines(7, &plans, &by_model, &by_account, 80, None, "Totals by account");
        let shell_text = shell_lines.iter().map(Line::plain).collect::<Vec<_>>().join("\n");
        assert!(!shell_text.contains("cg_123456abcdef"), "{shell_text}");
        assert!(shell_text.contains("gpt-demo-large (ChatGPT · o…@example.com)"), "{shell_text}");
        assert!(shell_text.contains("  ChatGPT · o…@example.com · "), "{shell_text}");
        assert!(shell_text.contains("worth $0.01, in your plan"), "{shell_text}");
        assert!(shell_text.contains("plan · price not known"), "{shell_text}");
        assert!(shell_text.contains("$0.03 paid"), "{shell_text}");
        assert!(shell_text.contains("· free"), "{shell_text}");
        assert!(shell_text.contains("mystery-model (Custom)"), "{shell_text}");
        assert!(shell_text.contains("price not known"), "{shell_text}");
        // Single ChatGPT account used across two models gets no spurious #tag suffix.
        assert!(!shell_text.contains("#cdef"), "{shell_text}");
        // Long by-model row prints on two lines at 80 cols with no line wider than 80.
        assert!(shell_lines.iter().any(|l| l.plain() == "  gpt-demo-large (ChatGPT · o…@example.com)"), "{shell_text}");
        assert!(shell_lines.iter().any(|l| l.plain() == "    924 tokens · worth $0.01, in your plan"), "{shell_text}");
        for line in &shell_lines {
            assert!(line.width() <= 80, "shell line too wide: {:?}", line.plain());
        }

        // Interactive /usage screen at 80 columns matches and never truncates worth/plan text.
        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 30), paper.clone(), Paint::PLAIN, eva_tui::Editor::default());
        render_ledger_screen(&mut screen, 7, &plans, &by_model, &by_account).unwrap();
        let shown = eva_tui::testing::show(paper.text().as_bytes(), 80);
        let tui_text = shown.join("\n");
        assert!(!tui_text.contains("cg_123456abcdef"), "{tui_text}");
        assert!(tui_text.contains("gpt-demo-large (ChatGPT · o…@example.com)"), "{tui_text}");
        assert!(tui_text.contains("worth $0.01, in your plan"), "{tui_text}");
        assert!(tui_text.contains("plan · price not known"), "{tui_text}");
        assert!(tui_text.contains("$0.03 paid"), "{tui_text}");
        assert!(tui_text.contains("· free"), "{tui_text}");
        for line in &shown {
            assert!(eva_tui::width(line) <= 80, "screen line too wide: {line:?}");
        }
    }

    #[test]
    fn chatgpt_ledger_distinguishes_unknown_and_colliding_masked_accounts_purely_in_memory() {
        // 1. Unknown / signed-out ChatGPT accounts (no plans, no disk): privacy-preserving, stable, distinct.
        let unknown_models = vec![
            LedgerRow { account: "cg_123456abcdef".into(), model: "gpt-demo-large".into(), kind: "plan".into(), read: 924, dollars: Some(0.01), ..LedgerRow::default() },
            LedgerRow { account: "cg_987654fedcba".into(), model: "gpt-demo-large".into(), kind: "plan".into(), read: 500, dollars: Some(0.01), ..LedgerRow::default() },
            LedgerRow { account: "cg_aaaaaaaa1234".into(), model: "gpt-demo-small".into(), kind: "plan".into(), read: 300, dollars: Some(0.01), ..LedgerRow::default() },
            LedgerRow { account: "cg_bbbbbbbb1234".into(), model: "gpt-demo-small".into(), kind: "plan".into(), read: 200, dollars: Some(0.01), ..LedgerRow::default() },
            LedgerRow { account: "cg_".into(), model: "demo".into(), kind: "paid".into(), read: 10, ..LedgerRow::default() },
            LedgerRow { account: "cg_0123456789AB".into(), model: "demo".into(), kind: "paid".into(), read: 10, ..LedgerRow::default() },
            LedgerRow { account: "chatgpt".into(), model: "gpt-5.4".into(), kind: "plan".into(), read: 10, ..LedgerRow::default() },
        ];
        let labels = ledger_account_labels(&[], &unknown_models, &[]);
        assert_eq!(labels.get("cg_123456abcdef").map(String::as_str), Some("ChatGPT #cdef"));
        assert_eq!(labels.get("cg_987654fedcba").map(String::as_str), Some("ChatGPT #dcba"));
        assert_eq!(labels.get("cg_aaaaaaaa1234").map(String::as_str), Some("ChatGPT #aa1234"));
        assert_eq!(labels.get("cg_bbbbbbbb1234").map(String::as_str), Some("ChatGPT #bb1234"));
        // Non-cg_<12-lower-hex> keys are never rewritten.
        assert!(!labels.contains_key("cg_"));
        assert!(!labels.contains_key("cg_0123456789AB"));
        assert!(!labels.contains_key("chatgpt"));

        // 2. Two distinct ChatGPT accounts with the SAME masked name stay distinguishable, and raw emails are shortened.
        let colliding_plans = vec![
            AccountQuota { key: "chatgpt:123456abcdef".into(), program: "ChatGPT".into(), account: Some("one@example.com".into()), ..AccountQuota::default() },
            AccountQuota { key: "chatgpt:987654fedcba".into(), program: "ChatGPT".into(), account: Some("other@example.com".into()), ..AccountQuota::default() },
            AccountQuota { key: "chatgpt:00000000000a".into(), program: "ChatGPT".into(), account: Some("ChatGPT".into()), ..AccountQuota::default() },
        ];
        let colliding_accounts = vec![
            AccountLedgerTotal { account: "cg_123456abcdef".into(), kind: "plan".into(), read: 924, dollars: Some(0.01), ..AccountLedgerTotal::default() },
            AccountLedgerTotal { account: "cg_987654fedcba".into(), kind: "plan".into(), read: 500, unknown_price: true, ..AccountLedgerTotal::default() },
            AccountLedgerTotal { account: "cg_00000000000a".into(), kind: "plan".into(), read: 100, dollars: Some(0.001), ..AccountLedgerTotal::default() },
        ];
        let colliding_models = vec![
            LedgerRow { account: "cg_123456abcdef".into(), model: "gpt-demo-large".into(), kind: "plan".into(), read: 924, dollars: Some(0.01), ..LedgerRow::default() },
            LedgerRow { account: "cg_987654fedcba".into(), model: "gpt-demo-large".into(), kind: "plan".into(), read: 500, unknown_price: true, ..LedgerRow::default() },
        ];
        let colliding = ledger_account_labels(&colliding_plans, &colliding_models, &colliding_accounts);
        assert_eq!(colliding.get("cg_123456abcdef").map(String::as_str), Some("ChatGPT · o…@example.com #cdef"));
        assert_eq!(colliding.get("cg_987654fedcba").map(String::as_str), Some("ChatGPT · o…@example.com #dcba"));
        assert_eq!(colliding.get("cg_00000000000a").map(String::as_str), Some("ChatGPT"));

        let rows = ledger_lines(7, &colliding_plans, &colliding_models, &colliding_accounts, 80, Some(12), "Totals by account");
        let text = rows.iter().map(Line::plain).collect::<Vec<_>>().join("\n");
        assert!(!text.contains("one@example.com") && !text.contains("other@example.com"), "{text}");
        assert!(!text.contains("cg_123456abcdef") && !text.contains("cg_987654fedcba"), "{text}");
        assert!(text.contains("ChatGPT · o…@example.com #cdef"), "{text}");
        assert!(text.contains("ChatGPT · o…@example.com #dcba"), "{text}");
        assert!(text.contains("worth $0.01, in your plan"), "{text}");
        assert!(text.contains("plan · price not known"), "{text}");
        assert!(text.contains("worth under 1 cent, in your plan"), "{text}");
        for row in &rows {
            assert!(row.width() <= 80, "row too wide: {:?}", row.plain());
        }
    }

    #[test]
    fn silent_plan_notes_wrap_in_plain_words_keep_urls_whole_and_keep_compact_accounts() {
        let now = plan_usage::parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let manage = eva_turns::plan::sign_in::MANAGE_USAGE;
        let chatgpt = AccountQuota {
            key: "chatgpt:123456abcdef".into(),
            program: "ChatGPT".into(),
            account: Some("o…@example.com".into()),
            plan: Some("ChatGPT plan".into()),
            unavailable_note: Some(format!("does not say how much is left · see {manage}")),
            last_tried_at: now,
            ..AccountQuota::default()
        };
        let legacy_long = AccountQuota {
            key: "chatgpt:987654fedcba".into(),
            program: "ChatGPT".into(),
            account: Some("p…@example.com".into()),
            plan: Some("ChatGPT plan".into()),
            unavailable_note: Some(format!("ChatGPT sign-in does not report remaining quota · see {manage}")),
            last_tried_at: now,
            ..AccountQuota::default()
        };
        let claude = AccountQuota {
            key: "claude:default".into(),
            program: "Claude Code".into(),
            account: Some("a…@example.com".into()),
            plan: Some("Max".into()),
            unavailable_note: Some("Claude Code reports its limit during a conversation".into()),
            last_tried_at: now,
            ..AccountQuota::default()
        };
        let plain_long = AccountQuota {
            key: "demo:long".into(),
            program: "DemoPlan".into(),
            unavailable_note: Some(
                "DemoPlan cannot report remaining usage from this computer until you start a conversation".into(),
            ),
            last_tried_at: now,
            ..AccountQuota::default()
        };
        let opencode = AccountQuota::unavailable("program:opencode", "OpenCode", None, None, now);
        let plans = vec![chatgpt.clone(), legacy_long, claude, plain_long, opencode];

        // At 80 and 79 columns (live /usage width at an 80-col terminal): readable in plain words,
        // help address whole on its own line, nothing cut, and compact accounts stay one line.
        for cols in [80usize, 79usize] {
            let rows = plans_lines(&plans, cols, now, 0, Signs::Full, false, false);
            let plain: Vec<String> = rows.iter().map(Line::plain).collect();
            let text = plain.join("\n");
            assert!(plain.iter().any(|l| l == "ChatGPT · o…@example.com · ChatGPT plan · does not say how much is left"), "{text}");
            assert!(plain.iter().any(|l| l == &format!("  see {manage}")), "{text}");
            assert!(plain.iter().any(|l| l == "ChatGPT · p…@example.com · ChatGPT plan"), "{text}");
            assert!(plain.iter().any(|l| l == "  ChatGPT sign-in does not report remaining quota"), "{text}");
            assert!(plain.iter().any(|l| l == "Claude Code · a…@example.com · Max"), "{text}");
            assert!(plain.iter().any(|l| l == "  Claude Code reports its limit during a conversation"), "{text}");
            assert!(plain.iter().any(|l| l == "OpenCode does not say how much is left"), "{text}");
            assert!(text.contains("until you start a") && text.contains("  conversation"), "{text}");
            for line in &plain {
                assert!(eva_tui::width(line) <= cols, "line too wide at {cols}: {line:?}");
                if !line.contains('@') {
                    assert!(!line.contains('…'), "unexpected truncation at {cols}: {line:?}");
                }
            }
        }

        // At 120 columns: ChatGPT fits cleanly on one line without unnecessary wrapping.
        let wide: Vec<String> = plans_lines(&[chatgpt.clone()], 120, now, 0, Signs::Full, false, false)
            .iter()
            .map(Line::plain)
            .collect();
        assert_eq!(
            wide,
            vec![
                "Your plans".to_string(),
                format!("ChatGPT · o…@example.com · ChatGPT plan · does not say how much is left · see {manage}"),
            ]
        );

        // NO_COLOR and Motion::Words never hide, clip or OSC-8-wrap any part of the URL.
        let no_color = Paint::new(Paint::PLAIN.theme(), eva_tui::Depth::None, Signs::Full);
        let nc_rows = plans_lines(&[chatgpt.clone()], 80, now, 0, Signs::Full, false, false);
        let nc_out: String = nc_rows.iter().map(|r| r.paint(no_color)).collect::<Vec<_>>().join("\n");
        assert!(nc_out.contains(manage), "{nc_out}");
        assert!(!nc_out.contains("38;") && !nc_out.contains("48;") && !nc_out.contains("\x1b]8;"), "{nc_out:?}");

        let paper = Paper::default();
        let mut screen = Screen::new(Script::new().sized(80, 24), paper.clone(), Paint::PLAIN, eva_tui::Editor::default());
        screen.set_motion(eva_tui::Motion::Words);
        render_plans_screen(&mut screen, &[chatgpt.clone()], now, 0).unwrap();
        let words_out = paper.text();
        assert!(words_out.contains("ChatGPT · o…@example.com · ChatGPT plan · does not say how much is left"), "{words_out}");
        assert!(words_out.contains(&format!("  see {manage}")), "{words_out}");
        assert!(!words_out.contains('\x1b'), "words mode must emit no escapes: {words_out:?}");

        // Even when a URL is wider than the terminal, it stays whole on one line (never clipped or split).
        let long_url = "https://example.com/account/settings/usage/remaining-details-page";
        let narrow_plan = AccountQuota {
            key: "chatgpt:000000000001".into(),
            program: "ChatGPT".into(),
            account: Some("o…@example.com".into()),
            plan: Some("ChatGPT plan".into()),
            unavailable_note: Some(format!("does not say how much is left · see {long_url}")),
            last_tried_at: now,
            ..AccountQuota::default()
        };
        let narrow: Vec<String> = plans_lines(&[narrow_plan], 35, now, 0, Signs::Full, true, false)
            .iter()
            .map(Line::plain)
            .collect();
        assert!(narrow.iter().any(|l| l.trim() == long_url), "URL must remain intact: {narrow:?}");
        assert!(narrow.iter().filter(|l| !l.contains('@')).all(|l| !l.contains('…')), "{narrow:?}");

        // JSON schema and keys stay unchanged.
        let json = serde_json::to_value(JsonUsage {
            days: 7,
            plans: vec![chatgpt],
            by_model: Vec::new(),
            by_account: Vec::new(),
            totals: compute_totals(&[]),
        })
        .unwrap();
        let plan_obj = json["plans"][0].as_object().unwrap();
        let keys: BTreeSet<&str> = plan_obj.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            BTreeSet::from(["key", "program", "account", "plan", "unavailable_note", "fetched_at", "last_tried_at"])
        );
        assert_eq!(plan_obj["unavailable_note"], format!("does not say how much is left · see {manage}"));
        let root_keys: BTreeSet<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(root_keys, BTreeSet::from(["days", "plans", "by_model", "by_account", "totals"]));
    }
}

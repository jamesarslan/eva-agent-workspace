//! How much of each signed-in plan or API-key balance is left, cached on disk and asked at most
//! once a minute.
//!
//! Every source follows Eva's sign-in rule: Eva never reads, copies or sends another program's
//! subscription token. Numbers come from the vendor's own program (`codex app-server`, Claude Code
//! stream events and `claude auth status`, ACP updates), Eva's own ChatGPT sign-in, or documented
//! balance endpoints queried with the person's own API key.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use eva_endpoints::{HttpResponse, Transport, UreqTransport};
use eva_model_codex::PlanReport;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context_store::write_atomic_json;

/// Serializes read-modify-write updates to `plan-usage.json` inside a process so concurrent
/// account polls and background refreshes never lose an account.
static CACHE_LOCK: Mutex<()> = Mutex::new(());

/// File name inside Eva's data folder. Contains only display metadata and percentages — never
/// tokens, keys or secrets.
pub const PLAN_USAGE_FILENAME: &str = "plan-usage.json";
/// Minimum interval between live quota checks for the same account.
pub const MIN_POLL_SECS: u64 = 60;
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

/// One usage window of a plan or key (for example `5 hours`, `week`, or a model-specific window).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaWindow {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub used_percent: f64,
    /// Unix timestamp in seconds when this window resets.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

impl QuotaWindow {
    /// Whether this window's reset time has already passed as of `now_epoch`.
    pub fn is_expired(&self, now_epoch: u64) -> bool {
        self.resets_at.is_some_and(|at| at <= now_epoch)
    }

    /// Used percentage as of `now_epoch`, returning `0.0` once the reset time has passed so an
    /// expired window is never shown or warned as used up.
    pub fn effective_percent(&self, now_epoch: u64) -> f64 {
        if self.is_expired(now_epoch) { 0.0 } else { self.used_percent }
    }
}

/// Credit or monetary balance reported for an account or API key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaCredits {
    #[serde(default)]
    pub unlimited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<String>,
}

/// Cached quota/balance snapshot for one signed-in account or API key.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccountQuota {
    pub key: String,
    pub program: String,
    /// Shortened account identifier such as `j…@example.com`, when the program tells it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<QuotaWindow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<QuotaCredits>,
    /// Dim note when the vendor does not report remaining quota.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable_note: Option<String>,
    /// Unix seconds when these numbers were actually obtained (`0` when never obtained).
    pub fetched_at: u64,
    /// Unix seconds of the last poll attempt (used for the 60-second throttle).
    pub last_tried_at: u64,
    /// True when returning previously cached numbers without a fresh answer.
    #[serde(skip)]
    pub stale: bool,
}

impl AccountQuota {
    pub fn has_numbers(&self) -> bool {
        !self.windows.is_empty() || self.credits.is_some()
    }

    pub fn unavailable(
        key: impl Into<String>,
        program: impl Into<String>,
        account: Option<String>,
        plan: Option<String>,
        now: u64,
    ) -> Self {
        let program = program.into();
        let note = format!("{program} does not say how much is left");
        Self {
            key: key.into(),
            program,
            account: account.map(|a| shorten_email(&a)),
            plan,
            windows: Vec::new(),
            credits: None,
            unavailable_note: Some(note),
            fetched_at: 0,
            last_tried_at: now,
            stale: false,
        }
    }
}

/// On-disk cache of [`AccountQuota`] snapshots keyed by stable account key, plus persisted
/// 80 % / 95 % warning tiers so restarting Eva does not repeat a warning for the same window.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QuotaCache {
    pub accounts: BTreeMap<String, AccountQuota>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub warned: BTreeMap<String, u8>,
}

impl QuotaCache {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(PLAN_USAGE_FILENAME)
    }

    fn load_unlocked(data_dir: &Path) -> Self {
        let path = Self::path(data_dir);
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn load(data_dir: &Path) -> Self {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        Self::load_unlocked(data_dir)
    }

    /// Merge `self` with any concurrent on-disk updates and write atomically so no account is lost.
    pub fn save(&self, data_dir: &Path) {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut merged = Self::load_unlocked(data_dir);
        for (key, incoming) in &self.accounts {
            let take_incoming = match merged.accounts.get(key) {
                None => true,
                Some(disk) => {
                    incoming.last_tried_at > disk.last_tried_at
                        || (incoming.last_tried_at == disk.last_tried_at
                            && (incoming.fetched_at > disk.fetched_at
                                || (incoming.fetched_at == disk.fetched_at && incoming.has_numbers() && !disk.has_numbers())))
                }
            };
            if take_incoming {
                merged.accounts.insert(key.clone(), incoming.clone());
            }
        }
        for (key, &tier) in &self.warned {
            let entry = merged.warned.entry(key.clone()).or_insert(0);
            if tier > *entry {
                *entry = tier;
            }
        }
        let _ = write_atomic_json(&Self::path(data_dir), &merged);
    }

    /// Atomically update a single account key on disk without disturbing any other account.
    pub fn update_account<F>(data_dir: &Path, key: &str, update: F) -> Option<AccountQuota>
    where
        F: FnOnce(Option<AccountQuota>) -> Option<AccountQuota>,
    {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = Self::load_unlocked(data_dir);
        let existing = cache.accounts.get(key).cloned();
        let next = update(existing);
        if let Some(quota) = &next {
            cache.accounts.insert(key.to_string(), quota.clone());
            let _ = write_atomic_json(&Self::path(data_dir), &cache);
        }
        next
    }

    /// Check 80 % and 95 % thresholds for `windows` of `account_key`, persisting the seen tiers
    /// into `plan-usage.json` so each window warns at most once per tier even across restarts.
    /// Expired windows (`resets_at <= now_epoch`) never warn.
    pub fn check_and_save_warnings(
        data_dir: &Path,
        account_key: &str,
        plan_name: &str,
        windows: &[QuotaWindow],
        now_epoch: u64,
        utc_offset_secs: i32,
    ) -> Vec<String> {
        let _guard = CACHE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cache = Self::load_unlocked(data_dir);
        let now_min = now_epoch / 60;
        let before = cache.warned.clone();
        // Prune expired entries whose reset minute has passed.
        cache.warned.retain(|k, _| {
            k.rsplit_once('|')
                .and_then(|(_, min_str)| min_str.parse::<u64>().ok())
                .is_none_or(|reset_min| reset_min == 0 || reset_min > now_min)
        });
        let mut out = Vec::new();
        for win in windows {
            if win.is_expired(now_epoch) {
                continue;
            }
            let reset_min = win.resets_at.map(|at| (at + 30) / 60).unwrap_or(0);
            let wkey = format!(
                "{account_key}|{}|{}|{reset_min}",
                win.label,
                win.model.as_deref().unwrap_or("")
            );
            let tier = if win.used_percent >= 95.0 {
                95
            } else if win.used_percent >= 80.0 {
                80
            } else {
                0
            };
            if tier == 0 {
                cache.warned.remove(&wkey);
                continue;
            }
            let prev = cache.warned.get(&wkey).copied().unwrap_or(0);
            if tier <= prev {
                continue;
            }
            cache.warned.insert(wkey, tier);
            let pct = win.used_percent.round() as u64;
            let scope = match &win.model {
                Some(model) => format!("{plan_name} ({model})"),
                None => plan_name.to_string(),
            };
            let reset = win
                .resets_at
                .map(|at| format!(", {}", format_reset(now_epoch, at, utc_offset_secs)))
                .unwrap_or_default();
            out.push(format!("{scope}: {pct} % of the {} is used{reset}", win.label));
        }
        if cache.warned != before {
            let _ = write_atomic_json(&Self::path(data_dir), &cache);
        }
        out
    }

    /// Return cached numbers when polled within [`MIN_POLL_SECS`], otherwise call `fetch`.
    /// On failure, previously cached numbers are preserved with their original `fetched_at` time
    /// and `stale = true`, while `last_tried_at` advances so callers wait a minute before retrying.
    pub fn poll<F>(&mut self, key: &str, now: u64, fetch: F) -> Option<AccountQuota>
    where
        F: FnOnce() -> Option<AccountQuota>,
    {
        if let Some(existing) = self.accounts.get(key) {
            if now.saturating_sub(existing.last_tried_at) < MIN_POLL_SECS {
                let mut out = existing.clone();
                out.stale = out.fetched_at > 0 && out.fetched_at < now;
                return Some(out);
            }
        }
        match fetch() {
            Some(mut fresh) => {
                fresh.key = key.to_string();
                fresh.last_tried_at = now;
                if fresh.has_numbers() && fresh.fetched_at == 0 {
                    fresh.fetched_at = now;
                }
                fresh.stale = false;
                self.accounts.insert(key.to_string(), fresh.clone());
                Some(fresh)
            }
            None => {
                if let Some(existing) = self.accounts.get_mut(key) {
                    existing.last_tried_at = now;
                    let mut out = existing.clone();
                    out.stale = out.fetched_at > 0;
                    return Some(out);
                }
                None
            }
        }
    }

    /// Merge live stream windows (such as Claude Code `rate_limit_event`) into the cache.
    pub fn record_windows(
        &mut self,
        key: &str,
        program: &str,
        account: Option<String>,
        plan: Option<String>,
        new_windows: Vec<QuotaWindow>,
        now: u64,
    ) {
        if new_windows.is_empty() {
            return;
        }
        let entry = self.accounts.entry(key.to_string()).or_insert_with(|| AccountQuota {
            key: key.to_string(),
            program: program.to_string(),
            ..AccountQuota::default()
        });
        entry.program = program.to_string();
        if let Some(acc) = account {
            entry.account = Some(shorten_email(&acc));
        }
        if let Some(p) = plan {
            entry.plan = Some(p);
        }
        for win in new_windows {
            if let Some(existing) = entry
                .windows
                .iter_mut()
                .find(|w| w.label == win.label && w.model == win.model)
            {
                *existing = win;
            } else {
                entry.windows.push(win);
            }
        }
        entry.unavailable_note = None;
        entry.fetched_at = now;
        entry.last_tried_at = now;
        entry.stale = false;
    }
}

pub fn now_epoch() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Shorten an e-mail address to `"j…@example.com"` (or return non-email identifiers cleanly).
pub fn shorten_email(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return trimmed.to_string();
    };
    if local.is_empty() || domain.is_empty() {
        return trimmed.to_string();
    }
    let first = local.chars().next().unwrap_or_default();
    if local.ends_with('…') || local.ends_with("...") {
        return trimmed.to_string();
    }
    format!("{first}…@{domain}")
}

/// Civil date-time in a fixed UTC offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Civil {
    days: i64,
    year: i32,
    month: u32,
    day: u32,
    weekday: u32, // 0 = Sunday .. 6 = Saturday
    hour: u32,
    minute: u32,
}

fn civil_from_epoch(epoch: u64, utc_offset_secs: i32) -> Civil {
    let shifted = (epoch as i64).saturating_add(i64::from(utc_offset_secs));
    let days = shifted.div_euclid(86_400);
    let secs_of_day = shifted.rem_euclid(86_400) as u32;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    // 1970-01-01 was Thursday (4).
    let weekday = (days + 4).rem_euclid(7) as u32;
    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(month <= 2)) as i32;
    Civil { days, year, month, day, weekday, hour, minute }
}

fn weekday_name(weekday: u32) -> &'static str {
    match weekday {
        0 => "Sunday",
        1 => "Monday",
        2 => "Tuesday",
        3 => "Wednesday",
        4 => "Thursday",
        5 => "Friday",
        _ => "Saturday",
    }
}

fn month_short(month: u32) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    }
}

/// Format `"HH:MM"` in the given UTC offset (for `"as of 14:02"`).
pub fn format_clock(epoch: u64, utc_offset_secs: i32) -> String {
    let c = civil_from_epoch(epoch, utc_offset_secs);
    format!("{:02}:{:02}", c.hour, c.minute)
}

/// Format a reset timestamp in plain English relative to `now_epoch` in the caller's timezone:
/// - Same local calendar day: `"new at 14:20"`
/// - Tomorrow (including over midnight) through +6 days: `"new on Tuesday 10:00"`
/// - Beyond 6 days: `"new on 12 Jan 10:00"`
pub fn format_reset(now_epoch: u64, reset_epoch: u64, utc_offset_secs: i32) -> String {
    if reset_epoch <= now_epoch {
        return "new now".into();
    }
    let now = civil_from_epoch(now_epoch, utc_offset_secs);
    let at = civil_from_epoch(reset_epoch, utc_offset_secs);
    let day_diff = at.days - now.days;
    if day_diff <= 0 {
        format!("new at {:02}:{:02}", at.hour, at.minute)
    } else if day_diff <= 6 {
        format!("new on {} {:02}:{:02}", weekday_name(at.weekday), at.hour, at.minute)
    } else {
        format!("new on {} {} {:02}:{:02}", at.day, month_short(at.month), at.hour, at.minute)
    }
}

/// Tracks 80 % and 95 % threshold warnings so each window warns at most once per tier.
#[derive(Clone, Debug, Default)]
pub struct WarnTracker {
    seen: BTreeMap<(String, String, Option<String>, Option<u64>), u8>,
}

impl WarnTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Return quiet warning lines for any window that newly crossed 80 % or 95 %.
    /// If a window jumps directly past 95 %, only the 95 % line is emitted.
    pub fn check(
        &mut self,
        plan_name: &str,
        windows: &[QuotaWindow],
        now_epoch: u64,
        utc_offset_secs: i32,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for win in windows {
            if win.is_expired(now_epoch) {
                continue;
            }
            let key = (plan_name.to_string(), win.label.clone(), win.model.clone(), win.resets_at);
            let tier = if win.used_percent >= 95.0 {
                95
            } else if win.used_percent >= 80.0 {
                80
            } else {
                0
            };
            if tier == 0 {
                self.seen.remove(&key);
                continue;
            }
            let prev = self.seen.get(&key).copied().unwrap_or(0);
            if tier <= prev {
                continue;
            }
            self.seen.insert(key, tier);
            let pct = win.used_percent.round() as u64;
            let scope = match &win.model {
                Some(model) => format!("{plan_name} ({model})"),
                None => plan_name.to_string(),
            };
            let reset = win
                .resets_at
                .map(|at| format!(", {}", format_reset(now_epoch, at, utc_offset_secs)))
                .unwrap_or_default();
            out.push(format!("{scope}: {pct} % of the {} is used{reset}", win.label));
        }
        out
    }
}

/// Convert a Codex `account/rateLimits/read` [`PlanReport`] + optional `account/read` details into
/// an [`AccountQuota`].
pub fn from_codex_report(
    key: &str,
    email: Option<&str>,
    account_plan: Option<&str>,
    report: PlanReport,
    now: u64,
) -> AccountQuota {
    let plan = report
        .plan_type
        .or_else(|| account_plan.map(str::to_string))
        .map(|p| format_plan_name(&p));
    let windows = report
        .windows
        .into_iter()
        .map(|w| QuotaWindow {
            label: w.label,
            model: w.model,
            used_percent: w.used_percent,
            resets_at: w.resets_at,
        })
        .collect();
    let credits = report.credits.map(|c| QuotaCredits {
        unlimited: c.unlimited,
        balance: c.balance.map(|b| format_codex_credits(&b)),
        used: None,
        limit: None,
    });
    let mut quota = AccountQuota {
        key: key.to_string(),
        program: "Codex".into(),
        account: email.map(shorten_email),
        plan,
        windows,
        credits,
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    };
    if !quota.has_numbers() {
        quota.fetched_at = 0;
        quota.unavailable_note = Some("Codex did not return usage limits".into());
    }
    quota
}

fn format_codex_credits(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('$').trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.ends_with("credit") || lower.ends_with("credits") {
        return format!("{trimmed} left");
    }
    if let Ok(n) = trimmed.parse::<f64>() {
        if n.is_finite() {
            let num = if (n - n.round()).abs() < 1e-6 {
                format!("{:.0}", n.round())
            } else {
                let s = format!("{n:.2}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            };
            let unit = if (n - 1.0).abs() < 1e-6 { "credit" } else { "credits" };
            return format!("{num} {unit} left");
        }
    }
    format!("{trimmed} credits left")
}

pub fn format_plan_name(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "plus" => "Plus".into(),
        "pro" => "Pro".into(),
        "team" => "Team".into(),
        "enterprise" => "Enterprise".into(),
        "max" => "Max".into(),
        "free" => "Free".into(),
        "" => String::new(),
        _ => {
            let mut chars = trimmed.chars();
            match chars.next() {
                Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        }
    }
}

/// Parse a Claude Code `rate_limit_event` JSON object from `--output-format stream-json`.
pub fn parse_claude_rate_limit_event(event: &Value) -> Vec<QuotaWindow> {
    let info = event.get("rate_limit_info").filter(|v| v.is_object()).unwrap_or(event);
    let mut out = Vec::new();
    let rate_type = info["rateLimitType"]
        .as_str()
        .or_else(|| info["rate_limit_type"].as_str())
        .or_else(|| info["window"].as_str())
        .unwrap_or_default();
    let pct = info["utilization"]
        .as_f64()
        .or_else(|| info["usedPercent"].as_f64())
        .or_else(|| info["used_percent"].as_f64())
        .map(|v| if v <= 1.0 && v >= 0.0 { v * 100.0 } else { v });
    let resets_at = parse_timestamp_value(&info["resetsAt"])
        .or_else(|| parse_timestamp_value(&info["resets_at"]));
    if let Some(used_percent) = pct.filter(|v| v.is_finite()) {
        let (label, model) = claude_window_name(rate_type);
        out.push(QuotaWindow {
            label,
            model,
            used_percent: used_percent.clamp(0.0, 100.0),
            resets_at,
        });
    } else if info["status"].as_str() == Some("rejected") && !rate_type.is_empty() {
        let (label, model) = claude_window_name(rate_type);
        out.push(QuotaWindow { label, model, used_percent: 100.0, resets_at });
    }
    out
}

fn claude_window_name(rate_type: &str) -> (String, Option<String>) {
    match rate_type {
        "five_hour" | "5h" | "session" => ("5 hours".into(), None),
        "seven_day" | "7d" | "weekly" => ("week".into(), None),
        "seven_day_opus" => ("week".into(), Some("Opus".into())),
        "seven_day_sonnet" => ("week".into(), Some("Sonnet".into())),
        "overage" => ("overage".into(), None),
        "" => ("plan".into(), None),
        other => (other.replace('_', " "), None),
    }
}

/// Record a Claude Code `rate_limit_event` into `<data_dir>/plan-usage.json`.
pub fn record_claude_rate_limit(data_dir: &Path, event: &Value, now: u64) {
    let windows = parse_claude_rate_limit_event(event);
    if windows.is_empty() {
        return;
    }
    QuotaCache::update_account(data_dir, "claude:default", |existing| {
        let mut temp = QuotaCache::default();
        if let Some(prev) = existing {
            temp.accounts.insert("claude:default".into(), prev);
        }
        temp.record_windows("claude:default", "Claude Code", None, None, windows, now);
        temp.accounts.remove("claude:default")
    });
}

/// Parse `claude auth status --json` output into `(logged_in, email, plan)`.
pub fn parse_claude_auth_status(raw: &str) -> Option<(bool, Option<String>, Option<String>)> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let logged_in = v["loggedIn"].as_bool().unwrap_or(false);
    let email = v["email"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let plan = v["subscriptionType"]
        .as_str()
        .or_else(|| v["subscription"].as_str())
        .or_else(|| v["plan"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(format_plan_name);
    Some((logged_in, email, plan))
}

/// Fetch OpenRouter balance & key limits via `/api/v1/key` and `/api/v1/credits`.
pub fn fetch_openrouter_balance(base_url: &str, api_key: &str, now: u64) -> Option<AccountQuota> {
    fetch_openrouter_balance_with(&UreqTransport, base_url, api_key, now)
}

pub fn fetch_openrouter_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let base = base_url.trim().trim_end_matches('/');
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), format!("Bearer {}", api_key.trim()));
    let key_resp = get_json(transport, &format!("{base}/key"), &headers);
    let credits_resp = get_json(transport, &format!("{base}/credits"), &headers);
    if key_resp.is_none() && credits_resp.is_none() {
        return None;
    }
    let mut windows = Vec::new();
    let mut credits = QuotaCredits::default();
    let mut plan = None;
    let mut label = None;

    if let Some(body) = &key_resp {
        let data = &body["data"];
        if data["is_free_tier"].as_bool() == Some(true) {
            plan = Some("Free tier".into());
        }
        if let Some(name) = data["label"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            label = Some(name.to_string());
        }
        let limit = data["limit"].as_f64().filter(|n| n.is_finite() && *n > 0.0);
        let remaining = data["limit_remaining"].as_f64().filter(|n| n.is_finite());
        let usage = data["usage"].as_f64().filter(|n| n.is_finite());
        if let (Some(lim), Some(rem)) = (limit, remaining) {
            let used_pct = (((lim - rem).max(0.0) / lim) * 100.0).clamp(0.0, 100.0);
            windows.push(QuotaWindow {
                label: "key limit".into(),
                model: None,
                used_percent: used_pct,
                resets_at: None,
            });
            credits.limit = Some(format!("${lim:.2} limit"));
            credits.balance = Some(format!("${rem:.2} left"));
        }
        if let Some(u) = usage {
            credits.used = Some(format!("${u:.2} used"));
        }
    }
    if let Some(body) = &credits_resp {
        let data = &body["data"];
        if let (Some(total), Some(used)) = (data["total_credits"].as_f64(), data["total_usage"].as_f64()) {
            let left = (total - used).max(0.0);
            credits.balance = Some(format!("${left:.2} left"));
            credits.used = Some(format!("${used:.2} used"));
            credits.limit = Some(format!("${total:.2} credits"));
        }
    }
    let has_credits = credits.balance.is_some() || credits.used.is_some() || credits.limit.is_some();
    Some(AccountQuota {
        key: "openrouter:key".into(),
        program: "OpenRouter".into(),
        account: label,
        plan,
        windows,
        credits: has_credits.then_some(credits),
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Fetch DeepSeek API key balance via `GET /user/balance`.
pub fn fetch_deepseek_balance(base_url: &str, api_key: &str, now: u64) -> Option<AccountQuota> {
    fetch_deepseek_balance_with(&UreqTransport, base_url, api_key, now)
}

pub fn fetch_deepseek_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let root = base_url.trim().trim_end_matches('/').trim_end_matches("/v1");
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), format!("Bearer {}", api_key.trim()));
    let body = get_json(transport, &format!("{root}/user/balance"), &headers)?;
    let infos = body["balance_infos"].as_array()?;
    let mut parts = Vec::new();
    for info in infos {
        let currency = info["currency"].as_str().unwrap_or("USD");
        let total = info["total_balance"].as_str().unwrap_or("0");
        let sym = if currency == "USD" { "$" } else { "" };
        let suffix = if currency == "USD" { "" } else { currency };
        if suffix.is_empty() {
            parts.push(format!("{sym}{total} left"));
        } else {
            parts.push(format!("{total} {suffix} left"));
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(AccountQuota {
        key: "deepseek:key".into(),
        program: "DeepSeek".into(),
        account: None,
        plan: None,
        windows: Vec::new(),
        credits: Some(QuotaCredits { balance: Some(parts.join(", ")), ..QuotaCredits::default() }),
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Fetch Kimi Code API key usage via `GET {base}/usages`.
pub fn fetch_kimi_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let base = base_url.trim().trim_end_matches('/');
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), format!("Bearer {}", api_key.trim()));
    let body = get_json(transport, &format!("{base}/usages"), &headers)?;
    let mut windows = Vec::new();
    if let Some(limits) = body["limits"].as_array() {
        for item in limits {
            let detail = item.get("detail").unwrap_or(item);
            if let Some(pct) = ratio_percent(detail) {
                let label = item["name"]
                    .as_str()
                    .or_else(|| item["title"].as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| window_from_unit(&item["window"]));
                let resets_at = parse_timestamp_value(&detail["resetTime"])
                    .or_else(|| parse_timestamp_value(&detail["reset_at"]));
                windows.push(QuotaWindow { label, model: None, used_percent: pct, resets_at });
            }
        }
    }
    if windows.is_empty() {
        if let Some(pct) = ratio_percent(&body["usage"]) {
            let resets_at = parse_timestamp_value(&body["usage"]["resetTime"])
                .or_else(|| parse_timestamp_value(&body["usage"]["reset_at"]));
            windows.push(QuotaWindow { label: "quota".into(), model: None, used_percent: pct, resets_at });
        }
    }
    if windows.is_empty() {
        return None;
    }
    Some(AccountQuota {
        key: "kimi:key".into(),
        program: "Kimi Code".into(),
        account: None,
        plan: None,
        windows,
        credits: None,
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Fetch Z.AI / GLM API key quota via `GET /api/monitor/usage/quota/limit` (raw API key auth).
pub fn fetch_zai_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let origin = origin_of(base_url).unwrap_or("https://api.z.ai");
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), api_key.trim().to_string());
    let body = get_json(transport, &format!("{origin}/api/monitor/usage/quota/limit"), &headers)?;
    let data = &body["data"];
    let limits = data["limits"].as_array()?;
    let mut windows = Vec::new();
    for item in limits {
        let Some(pct) = item["percentage"].as_f64().filter(|v| v.is_finite()) else { continue };
        let label = match (item["unit"].as_u64(), item["number"].as_u64()) {
            (Some(3), Some(n)) => format!("{n} hours"),
            (Some(4), Some(1)) => "day".into(),
            (Some(4), Some(n)) => format!("{n} days"),
            (Some(6), Some(1)) => "week".into(),
            (Some(5), Some(1)) => "month".into(),
            _ => item["type"].as_str().unwrap_or("limit").to_ascii_lowercase().replace('_', " "),
        };
        let resets_at = parse_timestamp_value(&item["nextResetTime"]);
        windows.push(QuotaWindow { label, model: None, used_percent: pct.clamp(0.0, 100.0), resets_at });
    }
    if windows.is_empty() {
        return None;
    }
    let plan = data["level"].as_str().map(format_plan_name).filter(|s| !s.is_empty());
    Some(AccountQuota {
        key: "zai:key".into(),
        program: "Z.AI".into(),
        account: None,
        plan,
        windows,
        credits: None,
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Fetch MiniMax Token Plan remains via `GET /v1/token_plan/remains`.
pub fn fetch_minimax_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let base = base_url.trim().trim_end_matches('/');
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), format!("Bearer {}", api_key.trim()));
    let body = get_json(transport, &format!("{base}/token_plan/remains"), &headers)?;
    if body["base_resp"]["status_code"].as_i64().is_some_and(|c| c != 0) {
        return None;
    }
    let remains = body["model_remains"].as_array()?;
    let mut windows = Vec::new();
    for item in remains {
        let model = item["model_name"]
            .as_str()
            .filter(|m| !m.is_empty() && *m != "general")
            .map(str::to_string);
        if let Some(rem) = item["current_interval_remaining_percent"].as_f64() {
            let resets_at = parse_timestamp_value(&item["end_time"]);
            windows.push(QuotaWindow {
                label: "5 hours".into(),
                model: model.clone(),
                used_percent: (100.0 - rem).clamp(0.0, 100.0),
                resets_at,
            });
        }
        if let Some(rem) = item["current_weekly_remaining_percent"].as_f64() {
            let resets_at = parse_timestamp_value(&item["weekly_end_time"]);
            windows.push(QuotaWindow {
                label: "week".into(),
                model,
                used_percent: (100.0 - rem).clamp(0.0, 100.0),
                resets_at,
            });
        }
    }
    if windows.is_empty() {
        return None;
    }
    Some(AccountQuota {
        key: "minimax:key".into(),
        program: "MiniMax".into(),
        account: None,
        plan: None,
        windows,
        credits: None,
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Fetch Venice API key balances via `GET /api/v1/api_keys/rate_limits`.
pub fn fetch_venice_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let base = base_url.trim().trim_end_matches('/');
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), format!("Bearer {}", api_key.trim()));
    let body = get_json(transport, &format!("{base}/api_keys/rate_limits"), &headers)?;
    let bal = &body["data"]["balances"];
    let usd = bal["USD"].as_f64()?;
    let plan = body["data"]["apiTier"]["id"].as_str().map(format_plan_name).filter(|s| !s.is_empty());
    Some(AccountQuota {
        key: "venice:key".into(),
        program: "Venice".into(),
        account: None,
        plan,
        windows: Vec::new(),
        credits: Some(QuotaCredits { balance: Some(format!("${usd:.2} left")), ..QuotaCredits::default() }),
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Fetch OpenCode Go API key usage via `GET /zen/go/v1/usage`.
pub fn fetch_opencode_go_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    let origin = origin_of(base_url).unwrap_or("https://opencode.ai");
    let mut headers = BTreeMap::new();
    headers.insert("Authorization".into(), format!("Bearer {}", api_key.trim()));
    let body = get_json(transport, &format!("{origin}/zen/go/v1/usage"), &headers)?;
    let usage = &body["usage"];
    let mut windows = Vec::new();
    for (slot, label) in [("rolling", "5 hours"), ("weekly", "week"), ("monthly", "month")] {
        let w = &usage[slot];
        if let Some(pct) = w["percent"].as_f64().filter(|v| v.is_finite()) {
            windows.push(QuotaWindow {
                label: label.into(),
                model: None,
                used_percent: pct.clamp(0.0, 100.0),
                resets_at: parse_timestamp_value(&w["resetsAt"]),
            });
        }
    }
    if windows.is_empty() {
        return None;
    }
    Some(AccountQuota {
        key: "opencode-go:key".into(),
        program: "OpenCode Go".into(),
        account: None,
        plan: None,
        windows,
        credits: None,
        unavailable_note: None,
        fetched_at: now,
        last_tried_at: now,
        stale: false,
    })
}

/// Dispatch a documented API-key balance query for services that publish one.
pub fn fetch_api_key_balance(base_url: &str, api_key: &str, now: u64) -> Option<AccountQuota> {
    fetch_api_key_balance_with(&UreqTransport, base_url, api_key, now)
}

pub fn fetch_api_key_balance_with(
    transport: &dyn Transport,
    base_url: &str,
    api_key: &str,
    now: u64,
) -> Option<AccountQuota> {
    if api_key.trim().is_empty() {
        return None;
    }
    let lower = base_url.trim().to_ascii_lowercase();
    if lower.contains("openrouter.ai") {
        fetch_openrouter_balance_with(transport, base_url, api_key, now)
    } else if lower.contains("api.deepseek.com") {
        fetch_deepseek_balance_with(transport, base_url, api_key, now)
    } else if lower.contains("api.kimi.ai") || lower.contains("api.kimi.com") {
        fetch_kimi_balance_with(transport, base_url, api_key, now)
    } else if lower.contains("api.z.ai") || lower.contains("bigmodel.cn") {
        fetch_zai_balance_with(transport, base_url, api_key, now)
    } else if lower.contains("api.minimax.io") {
        fetch_minimax_balance_with(transport, base_url, api_key, now)
    } else if lower.contains("api.venice.ai") {
        fetch_venice_balance_with(transport, base_url, api_key, now)
    } else if lower.contains("opencode.ai") && lower.contains("/go") {
        fetch_opencode_go_balance_with(transport, base_url, api_key, now)
    } else {
        None
    }
}

/// Whether `base_url` is a service with a documented API-key balance endpoint.
pub fn supports_key_balance(base_url: &str) -> bool {
    let lower = base_url.trim().to_ascii_lowercase();
    lower.contains("openrouter.ai")
        || lower.contains("api.deepseek.com")
        || lower.contains("api.kimi.ai")
        || lower.contains("api.kimi.com")
        || lower.contains("api.z.ai")
        || lower.contains("bigmodel.cn")
        || lower.contains("api.minimax.io")
        || lower.contains("api.venice.ai")
        || (lower.contains("opencode.ai") && lower.contains("/go"))
}

fn get_json(transport: &dyn Transport, url: &str, headers: &BTreeMap<String, String>) -> Option<Value> {
    let HttpResponse { status, body, .. } = transport.request("GET", url, headers, None, HTTP_TIMEOUT);
    (200..300).contains(&status).then(|| serde_json::from_slice(&body).ok()).flatten()
}

fn origin_of(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    let scheme_end = trimmed.find("://")?;
    let rest = &trimmed[scheme_end + 3..];
    match rest.find('/') {
        Some(pos) => Some(&trimmed[..scheme_end + 3 + pos]),
        None => Some(trimmed),
    }
}

fn ratio_percent(obj: &Value) -> Option<f64> {
    if let Some(ratio) = obj["used_ratio"].as_f64().filter(|v| v.is_finite()) {
        return Some((ratio * 100.0).clamp(0.0, 100.0));
    }
    let limit = obj["limit"].as_f64().filter(|v| v.is_finite() && *v > 0.0)?;
    let used = obj["used"]
        .as_f64()
        .or_else(|| obj["remaining"].as_f64().map(|r| (limit - r).max(0.0)))?;
    Some(((used / limit) * 100.0).clamp(0.0, 100.0))
}

fn window_from_unit(window: &Value) -> String {
    let dur = window["duration"].as_u64().unwrap_or(0);
    let unit = window["timeUnit"].as_str().unwrap_or_default().to_ascii_lowercase();
    match (dur, unit.as_str()) {
        (1, "day" | "days") => "day".into(),
        (7, "day" | "days") | (1, "week" | "weeks") => "week".into(),
        (1, "month" | "months") => "month".into(),
        (n, u) if n > 0 && !u.is_empty() => format!("{n} {u}"),
        _ => "quota".into(),
    }
}

/// Parse an epoch seconds/milliseconds number or an ISO-8601 timestamp string into unix seconds.
pub fn parse_timestamp_value(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return (n > 0).then_some(if n > 10_000_000_000 { n / 1_000 } else { n });
    }
    if let Some(s) = v.as_str() {
        if let Ok(n) = s.trim().parse::<u64>() {
            return (n > 0).then_some(if n > 10_000_000_000 { n / 1_000 } else { n });
        }
        return parse_iso_epoch(s);
    }
    None
}

/// Parse an ISO-8601 timestamp such as `"2026-12-26T14:20:00Z"` or `"2026-12-26T16:20:00+02:00"`
/// into unix epoch seconds.
pub fn parse_iso_epoch(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.len() < 19 {
        return None;
    }
    let year: i32 = s.get(0..4)?.parse().ok()?;
    if s.as_bytes().get(4) != Some(&b'-') || s.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    if !matches!(s.as_bytes().get(10), Some(b'T' | b't' | b' ')) {
        return None;
    }
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    let minute: u32 = s.get(14..16)?.parse().ok()?;
    let second: u32 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut rest = &s[19..];
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        rest = &after_dot[digits..];
    }
    let tz_offset: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else if rest.len() >= 5 && matches!(rest.as_bytes()[0], b'+' | b'-') {
        let sign: i64 = if rest.as_bytes()[0] == b'+' { 1 } else { -1 };
        let tz_h: i64 = rest.get(1..3)?.parse().ok()?;
        let min_start = if rest.as_bytes().get(3) == Some(&b':') { 4 } else { 3 };
        let tz_m: i64 = rest.get(min_start..min_start + 2)?.parse().ok()?;
        sign * (tz_h * 3_600 + tz_m * 60)
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second) - tz_offset;
    u64::try_from(secs).ok()
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeHttp {
        responses: BTreeMap<String, (u16, String)>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl FakeHttp {
        fn new(items: &[(&str, u16, &str)]) -> Self {
            Self {
                responses: items.iter().map(|(u, s, b)| ((*u).to_string(), (*s, (*b).to_string()))).collect(),
                calls: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl Transport for FakeHttp {
        fn request(
            &self,
            _method: &str,
            url: &str,
            _headers: &BTreeMap<String, String>,
            _body: Option<&[u8]>,
            _timeout: Duration,
        ) -> HttpResponse {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            match self.responses.get(url) {
                Some((status, body)) => HttpResponse {
                    status: *status,
                    headers: BTreeMap::new(),
                    body: body.as_bytes().to_vec(),
                },
                None => HttpResponse::empty(),
            }
        }
        fn is_listening(&self, _port: u16, _timeout: Duration) -> bool {
            false
        }
    }

    #[test]
    fn email_is_shortened_without_exposing_full_local_part() {
        assert_eq!(shorten_email("james@example.com"), "j…@example.com");
        assert_eq!(shorten_email("a@example.com"), "a…@example.com");
        assert_eq!(shorten_email("j…@example.com"), "j…@example.com");
        assert_eq!(shorten_email("workspace"), "workspace");
    }

    #[test]
    fn reset_times_handle_same_day_midnight_crossover_and_other_timezones() {
        // 2026-12-26 is Saturday.
        let sat_12_00_utc = parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let sat_14_20_utc = parse_iso_epoch("2026-12-26T14:20:00Z").unwrap();
        assert_eq!(format_reset(sat_12_00_utc, sat_14_20_utc, 0), "new at 14:20");

        // Crossing midnight in UTC: 23:50 Saturday -> 00:15 Sunday.
        let sat_23_50_utc = parse_iso_epoch("2026-12-26T23:50:00Z").unwrap();
        let sun_00_15_utc = parse_iso_epoch("2026-12-27T00:15:00Z").unwrap();
        assert_eq!(format_reset(sat_23_50_utc, sun_00_15_utc, 0), "new on Sunday 00:15");

        // Same instant in UTC+9 (Tokyo): 23:50Z = Sun 08:50, 00:15Z = Sun 09:15 (same local day!).
        assert_eq!(format_reset(sat_23_50_utc, sun_00_15_utc, 9 * 3_600), "new at 09:15");

        // In UTC-5 (New York): Sat 12:00Z = Sat 07:00, Tue 15:00Z = Tue 10:00.
        let tue_15_00_utc = parse_iso_epoch("2026-12-29T15:00:00Z").unwrap();
        assert_eq!(format_reset(sat_12_00_utc, tue_15_00_utc, -5 * 3_600), "new on Tuesday 10:00");

        // Over a week away: 2027-01-12 10:00 UTC.
        let jan_12_utc = parse_iso_epoch("2027-01-12T10:00:00Z").unwrap();
        assert_eq!(format_reset(sat_12_00_utc, jan_12_utc, 0), "new on 12 Jan 10:00");
    }

    #[test]
    fn throttle_prevents_second_question_within_a_minute_and_preserves_old_numbers() {
        let mut cache = QuotaCache::default();
        let mut calls = 0usize;
        let t0 = 1_798_000_000;
        let first = cache
            .poll("codex:default", t0, || {
                calls += 1;
                Some(AccountQuota {
                    program: "Codex".into(),
                    windows: vec![QuotaWindow { label: "5 hours".into(), used_percent: 34.0, ..Default::default() }],
                    fetched_at: t0,
                    ..Default::default()
                })
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert!(!first.stale);

        // 30 seconds later: must NOT ask again!
        let second = cache.poll("codex:default", t0 + 30, || {
            calls += 1;
            panic!("must not poll within a minute");
        });
        assert_eq!(calls, 1);
        let second = second.unwrap();
        assert!(second.stale);
        assert_eq!(second.fetched_at, t0);
        assert_eq!(second.windows[0].used_percent, 34.0);

        // 65 seconds later, fetch fails: keeps old numbers with original fetched_at and stale=true.
        let failed = cache
            .poll("codex:default", t0 + 65, || {
                calls += 1;
                None
            })
            .unwrap();
        assert_eq!(calls, 2);
        assert!(failed.stale);
        assert_eq!(failed.fetched_at, t0);
        assert_eq!(failed.windows[0].used_percent, 34.0);

        // 80 seconds later (only 15s after failed attempt): still throttled!
        let after_fail = cache.poll("codex:default", t0 + 80, || {
            calls += 1;
            panic!("must not retry within a minute after failure");
        });
        assert_eq!(calls, 2);
        assert!(after_fail.unwrap().stale);
    }

    #[test]
    fn warnings_fire_once_at_80_and_95_percent_and_reset_after_drop() {
        let mut tracker = WarnTracker::new();
        let now = parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let reset = parse_iso_epoch("2026-12-29T10:00:00Z").unwrap();
        let win = |pct| vec![QuotaWindow { label: "week".into(), model: None, used_percent: pct, resets_at: Some(reset) }];

        assert!(tracker.check("ChatGPT plan", &win(79.0), now, 0).is_empty());
        let w80 = tracker.check("ChatGPT plan", &win(82.0), now, 0);
        assert_eq!(w80, vec!["ChatGPT plan: 82 % of the week is used, new on Tuesday 10:00"]);
        // Same tier again -> silent.
        assert!(tracker.check("ChatGPT plan", &win(88.0), now, 0).is_empty());
        // Crosses 95% -> one quiet line.
        let w95 = tracker.check("ChatGPT plan", &win(95.0), now, 0);
        assert_eq!(w95, vec!["ChatGPT plan: 95 % of the week is used, new on Tuesday 10:00"]);
        // Still >= 95% -> silent.
        assert!(tracker.check("ChatGPT plan", &win(99.0), now, 0).is_empty());
        // Drops below 80% (reset) -> warns again next cycle.
        assert!(tracker.check("ChatGPT plan", &win(10.0), now, 0).is_empty());
        assert_eq!(tracker.check("ChatGPT plan", &win(96.0), now, 0).len(), 1);
    }

    #[test]
    fn openrouter_and_deepseek_fake_services_parse_credits_and_limits() {
        let http = FakeHttp::new(&[
            (
                "https://openrouter.ai/api/v1/key",
                200,
                r#"{"data":{"label":"work-key","limit":20.0,"limit_remaining":12.5,"usage":7.5,"is_free_tier":false}}"#,
            ),
            (
                "https://openrouter.ai/api/v1/credits",
                200,
                r#"{"data":{"total_credits":50.0,"total_usage":15.25}}"#,
            ),
            (
                "https://api.deepseek.com/user/balance",
                200,
                r#"{"is_available":true,"balance_infos":[{"currency":"USD","total_balance":"18.40"}]}"#,
            ),
        ]);
        let or = fetch_openrouter_balance_with(&http, "https://openrouter.ai/api/v1", "sk-or-demo", 1000).unwrap();
        assert_eq!(or.program, "OpenRouter");
        assert_eq!(or.windows.len(), 1);
        assert!((or.windows[0].used_percent - 37.5).abs() < 1e-6);
        assert_eq!(or.credits.as_ref().and_then(|c| c.balance.as_deref()), Some("$34.75 left"));

        let ds = fetch_deepseek_balance_with(&http, "https://api.deepseek.com/v1", "sk-demo", 1000).unwrap();
        assert_eq!(ds.program, "DeepSeek");
        assert_eq!(ds.credits.as_ref().and_then(|c| c.balance.as_deref()), Some("$18.40 left"));
    }

    #[test]
    fn claude_rate_limit_event_and_auth_status_parse_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let ev = serde_json::json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "allowed_warning",
                "rateLimitType": "five_hour",
                "utilization": 0.84,
                "resetsAt": 1_798_010_000u64
            }
        });
        record_claude_rate_limit(dir.path(), &ev, 1_798_000_000);
        let loaded = QuotaCache::load(dir.path());
        let claude = loaded.accounts.get("claude:default").unwrap();
        assert_eq!(claude.program, "Claude Code");
        assert_eq!(claude.fetched_at, 1_798_000_000);
        assert_eq!(claude.windows.len(), 1);
        assert_eq!(claude.windows[0].label, "5 hours");
        assert!((claude.windows[0].used_percent - 84.0).abs() < 1e-6);

        let status = parse_claude_auth_status(r#"{"loggedIn":true,"email":"alex@example.com","subscriptionType":"max"}"#).unwrap();
        assert_eq!(status, (true, Some("alex@example.com".into()), Some("Max".into())));
    }

    #[test]
    fn codex_credits_are_formatted_as_credits_not_dollars() {
        let report = eva_model_codex::PlanReport {
            plan_type: Some("plus".into()),
            windows: vec![],
            credits: Some(eva_model_codex::PlanCredits {
                has_credits: true,
                unlimited: false,
                balance: Some("120.00".into()),
            }),
        };
        let q = from_codex_report("codex:default", Some("user@example.com"), None, report, 1000);
        assert_eq!(q.credits.as_ref().and_then(|c| c.balance.as_deref()), Some("120 credits left"));
        assert_eq!(format_codex_credits("120"), "120 credits left");
        assert_eq!(format_codex_credits("1"), "1 credit left");
        assert_eq!(format_codex_credits("12.50"), "12.5 credits left");
    }

    #[test]
    fn concurrent_cache_updates_never_lose_an_account() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|s| {
            for i in 0..16u64 {
                let path = dir.path();
                s.spawn(move || {
                    let key = format!("acct:{i}");
                    QuotaCache::update_account(path, &key, |_| {
                        Some(AccountQuota {
                            key: key.clone(),
                            program: format!("Prog {i}"),
                            windows: vec![QuotaWindow {
                                label: "5 hours".into(),
                                model: None,
                                used_percent: i as f64,
                                resets_at: Some(2_000_000_000),
                            }],
                            fetched_at: 1_798_000_000 + i,
                            last_tried_at: 1_798_000_000 + i,
                            ..AccountQuota::default()
                        })
                    });
                });
            }
        });
        let loaded = QuotaCache::load(dir.path());
        assert_eq!(loaded.accounts.len(), 16);
        for i in 0..16u64 {
            assert!(loaded.accounts.contains_key(&format!("acct:{i}")), "missing acct:{i}");
        }
    }

    #[test]
    fn persistent_warnings_survive_restarts_and_skip_expired_windows() {
        let dir = tempfile::tempdir().unwrap();
        let now = parse_iso_epoch("2026-12-26T12:00:00Z").unwrap();
        let reset = parse_iso_epoch("2026-12-29T10:00:00Z").unwrap();
        let past = now - 120;

        // Expired window at 98%: effective_percent is 0 and must NOT warn.
        let expired = vec![QuotaWindow {
            label: "5 hours".into(),
            model: None,
            used_percent: 98.0,
            resets_at: Some(past),
        }];
        assert!(expired[0].is_expired(now));
        assert_eq!(expired[0].effective_percent(now), 0.0);
        assert!(QuotaCache::check_and_save_warnings(dir.path(), "claude:default", "Claude Code", &expired, now, 0).is_empty());

        // Active 82% window warns once, then stays silent even after "restart" (reloading from disk).
        let w82 = vec![QuotaWindow {
            label: "week".into(),
            model: Some("Gemini Models".into()),
            used_percent: 82.0,
            resets_at: Some(reset),
        }];
        let first = QuotaCache::check_and_save_warnings(dir.path(), "program:agy", "Antigravity", &w82, now, 0);
        assert_eq!(first, vec!["Antigravity (Gemini Models): 82 % of the week is used, new on Tuesday 10:00"]);
        let again = QuotaCache::check_and_save_warnings(dir.path(), "program:agy", "Antigravity", &w82, now + 60, 0);
        assert!(again.is_empty());

        // Crossing 95% warns once, then stays silent.
        let w96 = vec![QuotaWindow {
            label: "week".into(),
            model: Some("Gemini Models".into()),
            used_percent: 96.0,
            resets_at: Some(reset),
        }];
        let high = QuotaCache::check_and_save_warnings(dir.path(), "program:agy", "Antigravity", &w96, now + 120, 0);
        assert_eq!(high, vec!["Antigravity (Gemini Models): 96 % of the week is used, new on Tuesday 10:00"]);
        assert!(QuotaCache::check_and_save_warnings(dir.path(), "program:agy", "Antigravity", &w96, now + 180, 0).is_empty());
    }
}

//! Non-conversational rate-limit and quota queries for vendor coding programs (Claude Code and
//! Antigravity). Never sends a prompt, never costs tokens, always runs in an empty temporary
//! folder, enforces a strict timeout, and kills the entire process tree when a program hangs.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::process::{end_tree, hide_console_window};

/// Default time limit for asking a vendor program for its plan windows.
pub const LIMITS_TIMEOUT: Duration = Duration::from_secs(12);
/// Short grace period after closing stdin before killing a program that already answered.
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);

/// One rate-limit or quota window returned by a vendor coding program.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LimitWindow {
    /// Human-readable window label such as `"5 hours"` or `"week"`.
    pub label: String,
    /// Optional model or group scope (for example `"Fable"`, `"Gemini Models"`, `"Claude and GPT models"`).
    pub scope: Option<String>,
    /// Percentage of the window used (`0.0..=100.0`).
    pub used_percent: f64,
    /// Unix timestamp in seconds when the window resets, when reported.
    pub resets_at: Option<u64>,
}

/// Optional extra usage / overage balance reported by a vendor program.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtraUsage {
    pub enabled: bool,
    pub used: Option<f64>,
    pub limit: Option<f64>,
    pub currency: Option<String>,
}

/// Account metadata and current usage windows obtained without sending a message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProgramLimits {
    pub email: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<LimitWindow>,
    pub extra: Option<ExtraUsage>,
    /// True when the program confirmed a signed-in account or returned usage windows.
    pub signed_in: bool,
    /// True when an older program rejected `get_usage` with a control error (callers should keep
    /// any windows previously captured from live stream events with their original timestamp).
    pub unsupported_command: bool,
}

/// Run a short non-interactive command in an empty temporary folder with a strict deadline,
/// killing its whole process tree on timeout.
pub fn run_bounded_output(
    bin: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    let timeout = if timeout.is_zero() { LIMITS_TIMEOUT } else { timeout };
    let empty = tempfile::Builder::new().prefix("eva-limits-").tempdir().ok()?;
    let mut cmd = Command::new(bin);
    hide_console_window(&mut cmd);
    cmd.args(args)
        .current_dir(empty.path())
        .env_remove("EVA_API_BEARER_TOKEN")
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(512 * 1024).read_to_end(&mut buf);
        }
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(64 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                end_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                end_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    status.map(|st| (st.success(), stdout, stderr))
}

/// Ask Claude Code for its account info and current usage windows via stream-json control requests
/// (`initialize` + `get_usage`) without sending a message or spending tokens.
///
/// Closes stdin once answered and kills the process tree after `timeout` (defaults to 12 s).
pub fn query_claude_limits(bin: &Path, timeout: Duration) -> Option<ProgramLimits> {
    let timeout = if timeout.is_zero() { LIMITS_TIMEOUT } else { timeout };
    let empty = tempfile::Builder::new().prefix("eva-claude-limits-").tempdir().ok()?;

    let mut cmd = Command::new(bin);
    hide_console_window(&mut cmd);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--permission-prompt-tool",
        "stdio",
    ])
    .current_dir(empty.path())
    .env_remove("EVA_API_BEARER_TOKEN")
    .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take()?;

    let (tx, rx) = mpsc::channel::<Option<String>>();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            match line {
                Ok(text) => {
                    if tx.send(Some(text)).is_err() {
                        return;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = tx.send(None);
    });

    if let Some(input) = &mut stdin {
        let init_req =
            r#"{"type":"control_request","request_id":"a1","request":{"subtype":"initialize"}}"#;
        let usage_req =
            r#"{"type":"control_request","request_id":"a2","request":{"subtype":"get_usage"}}"#;
        let _ = writeln!(input, "{init_req}");
        let _ = writeln!(input, "{usage_req}");
        let _ = input.flush();
    }

    let deadline = Instant::now() + timeout;
    let mut init_resp: Option<Value> = None;
    let mut usage_resp: Option<Value> = None;

    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(Duration::from_millis(100))) {
            Ok(Some(line)) => {
                let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                if val["type"].as_str() != Some("control_response") {
                    continue;
                }
                let resp = &val["response"];
                match resp["request_id"].as_str() {
                    Some("a1") => init_resp = Some(resp.clone()),
                    Some("a2") => usage_resp = Some(resp.clone()),
                    _ => {}
                }
                if init_resp.is_some() && usage_resp.is_some() {
                    break;
                }
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }

    // Always close stdin at the end, allow a short clean exit, then end the entire process tree.
    drop(stdin);
    let stop_at = Instant::now() + SHUTDOWN_GRACE.min(deadline.saturating_duration_since(Instant::now()));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < stop_at => std::thread::sleep(Duration::from_millis(15)),
            _ => {
                end_tree(pid);
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let usage = usage_resp.as_ref()?;
    Some(parse_claude_control_responses(init_resp.as_ref(), usage))
}

/// Parse Claude Code's `a1` (`initialize`) and `a2` (`get_usage`) `control_response.response`
/// objects. `percent` and `utilization` in `get_usage` are percentages (`1` = 1%), NOT fractions.
pub fn parse_claude_control_responses(
    init_resp: Option<&Value>,
    usage_resp: &Value,
) -> ProgramLimits {
    let mut out = ProgramLimits::default();

    if let Some(init) = init_resp {
        if init["subtype"].as_str() == Some("success") {
            let acct = &init["response"]["account"];
            out.email = non_empty_str(&acct["email"]);
            out.plan = non_empty_str(&acct["subscriptionType"])
                .or_else(|| non_empty_str(&acct["subscription_type"]));
            let token_source = acct["tokenSource"].as_str().unwrap_or_default();
            if out.email.is_some()
                || out.plan.is_some()
                || (!token_source.is_empty() && token_source != "none")
            {
                out.signed_in = true;
            }
        }
    }

    if usage_resp["subtype"].as_str() == Some("error") {
        out.unsupported_command = true;
        return out;
    }

    let body = &usage_resp["response"];
    if let Some(sub) = non_empty_str(&body["subscription_type"])
        .or_else(|| non_empty_str(&body["subscriptionType"]))
    {
        out.plan = Some(sub);
        out.signed_in = true;
    }

    let available = body["rate_limits_available"].as_bool().unwrap_or(false);
    let limits_obj = &body["rate_limits"];
    if available && limits_obj.is_object() {
        out.signed_in = true;
        if let Some(arr) = limits_obj["limits"].as_array() {
            for item in arr {
                let Some(pct) = item["percent"]
                    .as_f64()
                    .or_else(|| item["utilization"].as_f64())
                    .filter(|v| v.is_finite())
                else {
                    continue;
                };
                let kind = item["kind"].as_str().unwrap_or_default();
                let model = non_empty_str(&item["scope"]["model"]["display_name"])
                    .or_else(|| non_empty_str(&item["scope"]["model"]["id"]))
                    .or_else(|| non_empty_str(&item["scope"]["model"]));
                let (label, scope) = match kind {
                    "session" => ("5 hours".to_string(), model),
                    "weekly_all" => ("week".to_string(), None),
                    "weekly_scoped" => ("week".to_string(), model),
                    "" => ("plan".to_string(), model),
                    other => (other.replace('_', " "), model),
                };
                let resets_at = parse_timestamp(&item["resets_at"])
                    .or_else(|| parse_timestamp(&item["resetsAt"]));
                out.windows.push(LimitWindow {
                    label,
                    scope,
                    used_percent: pct.clamp(0.0, 100.0),
                    resets_at,
                });
            }
        }
        // Fallback if `limits[]` was absent but `five_hour` / `seven_day` objects are present.
        if out.windows.is_empty() {
            for (slot, label) in [("five_hour", "5 hours"), ("seven_day", "week")] {
                let obj = &limits_obj[slot];
                let Some(pct) = obj["utilization"]
                    .as_f64()
                    .or_else(|| obj["percent"].as_f64())
                    .filter(|v| v.is_finite())
                else {
                    continue;
                };
                let resets_at = parse_timestamp(&obj["resets_at"])
                    .or_else(|| parse_timestamp(&obj["resetsAt"]));
                out.windows.push(LimitWindow {
                    label: label.to_string(),
                    scope: None,
                    used_percent: pct.clamp(0.0, 100.0),
                    resets_at,
                });
            }
        }
        let extra = &limits_obj["extra_usage"];
        if extra["is_enabled"].as_bool() == Some(true) {
            out.extra = Some(ExtraUsage {
                enabled: true,
                used: extra["used_credits"].as_f64().filter(|v| v.is_finite()),
                limit: extra["monthly_limit"].as_f64().filter(|v| v.is_finite()),
                currency: non_empty_str(&extra["currency"]),
            });
        }
    }

    out
}

/// Ask Antigravity for its usage groups via `agy usage --json` without sending a message.
pub fn query_antigravity_limits(bin: &Path, timeout: Duration) -> Option<ProgramLimits> {
    let (ok, stdout, _) = run_bounded_output(bin, &["usage", "--json"], timeout)?;
    if !ok {
        return None;
    }
    let text = String::from_utf8_lossy(&stdout);
    parse_antigravity_usage(&text)
}

/// Parse `agy usage --json` output (`command.data.groups[]` with `name` and `buckets[]` having
/// `window`, `remaining_fraction`, and `reset_time`).
pub fn parse_antigravity_usage(raw: &str) -> Option<ProgramLimits> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let data = if v["command"]["data"].is_object() {
        &v["command"]["data"]
    } else if v["data"].is_object() {
        &v["data"]
    } else {
        &v
    };
    let groups = data["groups"].as_array()?;
    let mut windows = Vec::new();
    for group in groups {
        let group_name = non_empty_str(&group["name"]);
        let Some(buckets) = group["buckets"].as_array() else {
            continue;
        };
        for bucket in buckets {
            let used_percent = if let Some(rem) =
                bucket["remaining_fraction"].as_f64().filter(|x| x.is_finite())
            {
                ((1.0 - rem) * 100.0).clamp(0.0, 100.0)
            } else if let Some(used) =
                bucket["used_fraction"].as_f64().filter(|x| x.is_finite())
            {
                (used * 100.0).clamp(0.0, 100.0)
            } else if let Some(pct) =
                bucket["used_percent"].as_f64().filter(|x| x.is_finite())
            {
                pct.clamp(0.0, 100.0)
            } else {
                continue;
            };
            let raw_win = bucket["window"].as_str().unwrap_or_default().trim();
            let label = match raw_win.to_ascii_lowercase().as_str() {
                "5h" | "five_hour" | "5 hours" | "session" => "5 hours".to_string(),
                "weekly" | "week" | "7d" | "seven_day" => "week".to_string(),
                "daily" | "day" | "1d" => "day".to_string(),
                "" => "quota".to_string(),
                other => other.replace('_', " "),
            };
            let resets_at = parse_timestamp(&bucket["reset_time"])
                .or_else(|| parse_timestamp(&bucket["resets_at"]))
                .or_else(|| parse_timestamp(&bucket["resetTime"]));
            windows.push(LimitWindow {
                label,
                scope: group_name.clone(),
                used_percent,
                resets_at,
            });
        }
    }
    let email = non_empty_str(&data["email"]).or_else(|| non_empty_str(&data["account"]["email"]));
    let plan = non_empty_str(&data["plan"])
        .or_else(|| non_empty_str(&data["tier"]))
        .or_else(|| non_empty_str(&data["subscription"]));
    if windows.is_empty() && email.is_none() && plan.is_none() {
        return None;
    }
    Some(ProgramLimits {
        email,
        plan,
        windows,
        extra: None,
        signed_in: true,
        unsupported_command: false,
    })
}

fn non_empty_str(v: &Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Parse an epoch seconds/milliseconds number or an ISO-8601 timestamp string into unix seconds.
pub fn parse_timestamp(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_u64() {
        return (n > 0).then_some(if n > 10_000_000_000 { n / 1_000 } else { n });
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Ok(n) = trimmed.parse::<u64>() {
            return (n > 0).then_some(if n > 10_000_000_000 { n / 1_000 } else { n });
        }
        return parse_iso_epoch(trimmed);
    }
    None
}

fn parse_iso_epoch(raw: &str) -> Option<u64> {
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
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = u64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + u64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs =
        days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second)
            - tz_offset;
    u64::try_from(secs).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        // A parallel fork can inherit our writable file and make exec fail with ETXTBSY.
        // Let a separate process open and close the script before we run it.
        let status = Command::new("/bin/sh")
            .args(["-c", r#"printf '%s' "$2" > "$1""#, "sh"])
            .arg(&path)
            .arg(format!("#!/bin/sh\n{body}\n"))
            .status()
            .unwrap();
        assert!(status.success(), "writing {name}");
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[test]
    fn parses_claude_get_usage_with_percent_not_fraction_and_scoped_models() {
        let init = serde_json::json!({
            "subtype": "success",
            "request_id": "a1",
            "response": {
                "account": {
                    "email": "user@example.com",
                    "subscriptionType": "max"
                }
            }
        });
        let usage = serde_json::json!({
            "subtype": "success",
            "request_id": "a2",
            "response": {
                "subscription_type": "max",
                "rate_limits_available": true,
                "rate_limits": {
                    "limits": [
                        {"kind": "session", "percent": 1, "resets_at": "2026-12-26T09:20:00+00:00", "scope": null},
                        {"kind": "weekly_all", "percent": 76, "resets_at": "2026-12-29T10:00:00+00:00", "scope": null},
                        {"kind": "weekly_scoped", "percent": 0, "resets_at": "2026-12-29T10:00:00+00:00", "scope": {"model": {"display_name": "Fable"}}}
                    ],
                    "five_hour": {"utilization": 1, "resets_at": "2026-12-26T09:20:00+00:00"},
                    "seven_day": {"utilization": 76, "resets_at": "2026-12-29T10:00:00+00:00"},
                    "extra_usage": {"is_enabled": false, "monthly_limit": null, "used_credits": null, "currency": null}
                }
            }
        });
        let parsed = parse_claude_control_responses(Some(&init), &usage);
        assert!(parsed.signed_in);
        assert!(!parsed.unsupported_command);
        assert_eq!(parsed.email.as_deref(), Some("user@example.com"));
        assert_eq!(parsed.plan.as_deref(), Some("max"));
        assert_eq!(parsed.windows.len(), 3);
        // 1 means 1 percent here — NEVER 100%!
        assert_eq!(parsed.windows[0].label, "5 hours");
        assert_eq!(parsed.windows[0].scope, None);
        assert!((parsed.windows[0].used_percent - 1.0).abs() < 1e-6);
        assert_eq!(parsed.windows[0].resets_at, parse_iso_epoch("2026-12-26T09:20:00+00:00"));
        assert_eq!(parsed.windows[1].label, "week");
        assert_eq!(parsed.windows[1].scope, None);
        assert!((parsed.windows[1].used_percent - 76.0).abs() < 1e-6);
        assert_eq!(parsed.windows[2].label, "week");
        assert_eq!(parsed.windows[2].scope.as_deref(), Some("Fable"));
        assert!((parsed.windows[2].used_percent - 0.0).abs() < 1e-6);
    }

    #[test]
    fn parses_claude_five_hour_and_seven_day_fallback_without_limits_array() {
        let usage = serde_json::json!({
            "subtype": "success",
            "request_id": "a2",
            "response": {
                "subscription_type": "pro",
                "rate_limits_available": true,
                "rate_limits": {
                    "five_hour": {"utilization": 1, "resets_at": "2026-12-26T09:20:00Z"},
                    "seven_day": {"utilization": 42, "resets_at": "2026-12-29T10:00:00Z"}
                }
            }
        });
        let parsed = parse_claude_control_responses(None, &usage);
        assert_eq!(parsed.windows.len(), 2);
        assert_eq!(parsed.windows[0].label, "5 hours");
        assert!((parsed.windows[0].used_percent - 1.0).abs() < 1e-6);
        assert_eq!(parsed.windows[1].label, "week");
        assert!((parsed.windows[1].used_percent - 42.0).abs() < 1e-6);
    }

    #[test]
    fn parses_antigravity_groups_and_remaining_fraction() {
        let raw = r#"{
            "command": {
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {"window": "5h", "remaining_fraction": 0.62, "reset_time": "2026-12-26T14:20:00Z"},
                                {"window": "weekly", "remaining_fraction": 0.24, "reset_time": "2026-12-29T10:00:00Z"}
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                {"window": "5h", "remaining_fraction": 0.90, "reset_time": "2026-12-26T14:20:00Z"},
                                {"window": "weekly", "remaining_fraction": 0.50, "reset_time": "2026-12-29T10:00:00Z"}
                            ]
                        }
                    ]
                }
            }
        }"#;
        let parsed = parse_antigravity_usage(raw).expect("parsed agy usage");
        assert!(parsed.signed_in);
        assert_eq!(parsed.windows.len(), 4);
        assert_eq!(parsed.windows[0].scope.as_deref(), Some("Gemini Models"));
        assert_eq!(parsed.windows[0].label, "5 hours");
        assert!((parsed.windows[0].used_percent - 38.0).abs() < 1e-6);
        assert_eq!(parsed.windows[1].scope.as_deref(), Some("Gemini Models"));
        assert_eq!(parsed.windows[1].label, "week");
        assert!((parsed.windows[1].used_percent - 76.0).abs() < 1e-6);
        assert_eq!(parsed.windows[2].scope.as_deref(), Some("Claude and GPT models"));
        assert_eq!(parsed.windows[2].label, "5 hours");
        assert!((parsed.windows[2].used_percent - 10.0).abs() < 1e-6);
        assert_eq!(parsed.windows[3].scope.as_deref(), Some("Claude and GPT models"));
        assert_eq!(parsed.windows[3].label, "week");
        assert!((parsed.windows[3].used_percent - 50.0).abs() < 1e-6);
    }

    #[cfg(unix)]
    #[test]
    fn stand_in_claude_answers_control_requests_and_closes_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let closed_marker = dir.path().join("stdin-closed");
        let bin = write_script(
            dir.path(),
            "claude",
            &format!(
                r#"
read -r line1
read -r line2
echo '{{"type":"control_response","response":{{"subtype":"success","request_id":"a1","response":{{"account":{{"email":"user@example.com","subscriptionType":"max"}}}}}}}}'
echo '{{"type":"control_response","response":{{"subtype":"success","request_id":"a2","response":{{"subscription_type":"max","rate_limits_available":true,"rate_limits":{{"limits":[{{"kind":"session","percent":20,"resets_at":"2026-12-26T09:20:00+00:00","scope":null}},{{"kind":"weekly_all","percent":76,"resets_at":"2026-12-29T10:00:00+00:00","scope":null}},{{"kind":"weekly_scoped","percent":0,"resets_at":"2026-12-29T10:00:00+00:00","scope":{{"model":{{"display_name":"Fable"}}}}}}]}}}}}}}}'
# Wait until stdin hits EOF, proving caller closes stdin at the end.
cat >/dev/null
touch "{}"
"#,
                closed_marker.display()
            ),
        );
        let got = query_claude_limits(&bin, Duration::from_secs(5)).expect("limits from stand-in");
        assert!(got.signed_in);
        assert_eq!(got.email.as_deref(), Some("user@example.com"));
        assert_eq!(got.plan.as_deref(), Some("max"));
        assert_eq!(got.windows.len(), 3);
        assert!((got.windows[0].used_percent - 20.0).abs() < 1e-6);
        assert!((got.windows[1].used_percent - 76.0).abs() < 1e-6);
        assert_eq!(got.windows[2].scope.as_deref(), Some("Fable"));
        assert!(closed_marker.exists(), "stdin must be closed at the end");
    }

    #[cfg(unix)]
    #[test]
    fn stand_in_older_claude_error_marks_unsupported_command() {
        let dir = tempfile::tempdir().unwrap();
        let bin = write_script(
            dir.path(),
            "claude",
            r#"
read -r line1
read -r line2
echo '{"type":"control_response","response":{"subtype":"success","request_id":"a1","response":{"account":{"email":"user@example.com","subscriptionType":"pro"}}}}'
echo '{"type":"control_response","response":{"subtype":"error","request_id":"a2","error":"Unknown subtype: get_usage"}}'
"#,
        );
        let got = query_claude_limits(&bin, Duration::from_secs(5)).expect("response from older stand-in");
        assert!(got.signed_in);
        assert!(got.unsupported_command);
        assert!(got.windows.is_empty());
        assert_eq!(got.email.as_deref(), Some("user@example.com"));
        assert_eq!(got.plan.as_deref(), Some("pro"));
    }

    #[cfg(unix)]
    #[test]
    fn stand_in_antigravity_answers_and_hanging_program_kills_process_tree() {
        let dir = tempfile::tempdir().unwrap();
        let agy = write_script(
            dir.path(),
            "agy",
            r#"
if [ "$1" = "usage" ] && [ "$2" = "--json" ]; then
  echo '{"command":{"data":{"groups":[{"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.62,"reset_time":"2026-12-26T14:20:00Z"}]},{"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":0.30,"reset_time":"2026-12-29T10:00:00Z"}]}]}}}'
  exit 0
fi
exit 1
"#,
        );
        let got = query_antigravity_limits(&agy, Duration::from_secs(5)).expect("agy limits");
        assert_eq!(got.windows.len(), 2);
        assert_eq!(got.windows[0].scope.as_deref(), Some("Gemini Models"));
        assert!((got.windows[0].used_percent - 38.0).abs() < 1e-6);
        assert_eq!(got.windows[1].scope.as_deref(), Some("Claude and GPT models"));
        assert!((got.windows[1].used_percent - 70.0).abs() < 1e-6);

        // Hanging program spawning a background child: must return None promptly and kill the tree.
        let pid_file = dir.path().join("child.pid");
        let hanger = write_script(
            dir.path(),
            "hang",
            &format!("sleep 30 &\necho $! > \"{}\"\nwait\n", pid_file.display()),
        );
        let started = Instant::now();
        assert!(query_claude_limits(&hanger, Duration::from_millis(300)).is_none());
        assert!(started.elapsed() < Duration::from_secs(3));
        if let Ok(raw) = std::fs::read_to_string(&pid_file) {
            if let Ok(child_pid) = raw.trim().parse::<u32>() {
                std::thread::sleep(Duration::from_millis(50));
                let alive = Command::new("kill")
                    .args(["-0", &child_pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                assert!(!alive, "grandchild process {child_pid} should have been killed with process tree");
            }
        }
    }
}

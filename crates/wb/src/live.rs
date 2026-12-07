//! Live "what is the agent doing" telemetry read from a harness NDJSON stream.
//!
//! omp (with intent tracing on) puts a short sentence on every tool start:
//! `{"type":"tool_execution_start","toolCallId":"…","toolName":"read","args":{…},"intent":"Reading hello.txt content"}`.
//! wb keeps the newest one per harness invocation, appends it as the last segment of the
//! heartbeat bubble and records it as a durable `step` event (rate limited).

use std::time::{Duration, Instant};

use serde_json::Value;

/// Longest intent kept (characters, after whitespace is collapsed).
pub const INTENT_MAX_CHARS: usize = 110;
/// At most one `step` event per this interval; a newer step waiting meanwhile replaces an older one.
pub const STEP_MIN_INTERVAL: Duration = Duration::from_secs(1);
/// Hard ceiling of `step` events per harness invocation, so one very long stage cannot flood the
/// shared 10 000-row event ring.
pub const STEP_MAX_PER_INVOCATION: usize = 400;

/// One line, whitespace collapsed, control characters removed, clipped to `INTENT_MAX_CHARS`.
/// `None` when empty or when wb's secret / Trojan-Source scanner flags it.
pub fn sanitize_intent(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if !crate::security::scan_text("intent", &collapsed).is_empty() {
        return None;
    }
    Some(clip_chars(&collapsed, INTENT_MAX_CHARS))
}

/// At most `max` characters; a cut text ends with "…" (counted in `max`).
pub fn clip_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = s.chars().take(max - 1).collect();
    out = out.trim_end().to_string();
    out.push('…');
    out
}

/// A `tool_execution_start` event: tool name and its intent, when the stream really carries one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolStart {
    pub tool: String,
    /// Sanitized intent; `None` when the event has no `intent` string or it was dropped.
    pub intent: Option<String>,
    /// Raw shell command string when the tool start carries one (for `--forbid-command` checks).
    pub command: Option<String>,
}

fn extract_command_arg(obj: Option<&Value>) -> Option<String> {
    let map = obj?.as_object()?;
    for key in ["command", "cmd", "CommandLine", "command_line"] {
        if let Some(s) = map.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Reads a FreeHand `-p --json` tool start event:
/// `{"type":"tool_start","name":"bash","args":{"command":"...","description":"..."}}`.
/// Extracts `args.command` into `command` and `args.description` as the sanitized progress intent.
pub fn parse_freehand_tool_start(v: &Value) -> Option<ToolStart> {
    if v.get("type").and_then(Value::as_str) != Some("tool_start") {
        return None;
    }
    let raw_name = v.get("name").and_then(Value::as_str)?;
    let tool = sanitize_tool_name(raw_name)?;
    let args = v.get("args");
    let intent = args
        .and_then(|a| a.get("description"))
        .and_then(Value::as_str)
        .and_then(sanitize_intent);
    let command = extract_command_arg(args);
    Some(ToolStart { tool, intent, command })
}

/// Reads a tool start from an NDJSON event. The tool name comes from `toolName` (or `name`); the
/// intent only from a top-level `intent` string (omp's shape). Other harnesses without that
/// field simply yield no intent.
pub fn parse_tool_start(v: &Value) -> Option<ToolStart> {
    if v.get("type").and_then(Value::as_str) != Some("tool_execution_start") {
        return None;
    }
    let tool = v.get("toolName").or_else(|| v.get("name")).and_then(Value::as_str)?.to_string();
    let intent = v.get("intent").and_then(Value::as_str).and_then(sanitize_intent);
    let command = extract_command_arg(v.get("args").or_else(|| v.get("input")));
    Some(ToolStart { tool, intent, command })
}

/// A tool name as shown in the bubble: identifier characters only (no arguments can ride along),
/// at most 48 characters, and nothing wb's secret scanner flags.
pub fn sanitize_tool_name(raw: &str) -> Option<String> {
    let name: String = raw
        .trim()
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '(')
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        .take(48)
        .collect();
    if name.is_empty() || !crate::security::scan_text("tool", &name).is_empty() {
        return None;
    }
    Some(name)
}

/// agy `--output-format stream-json` tool start:
/// `{"event":"step_update","step_update":{"step_index":2,"state":"ACTIVE","step_type":"tool","tool_name":"write_file","tool_info":{…}}}`.
/// agy's stream carries no intent sentence, so `intent` is always `None`; the tool's parameters
/// and output are never read. Returns the step index too (agy may repeat an ACTIVE update).
pub fn parse_agy_tool_start(v: &Value) -> Option<(i64, ToolStart)> {
    if v.get("event").and_then(Value::as_str) != Some("step_update") {
        return None;
    }
    let su = v.get("step_update")?;
    if su.get("step_type").and_then(Value::as_str) != Some("tool") || su.get("state").and_then(Value::as_str) != Some("ACTIVE") {
        return None;
    }
    let raw = su
        .get("tool_name")
        .and_then(Value::as_str)
        .or_else(|| su.get("tool_info").and_then(|t| t.get("name")).and_then(Value::as_str))?;
    let tool = sanitize_tool_name(raw)?;
    let idx = su.get("step_index").and_then(Value::as_i64).unwrap_or(-1);
    let command = extract_command_arg(
        su.get("tool_info")
            .and_then(|t| t.get("parameters").or_else(|| t.get("args"))),
    );
    Some((idx, ToolStart { tool, intent: None, command }))
}

/// `"{harness}/{model} · tool:{name}|thinking · turn {n} · {m}m{ss}s"` plus `" · {intent}"` when
/// there is one. The four leading fields are never cut; the intent is clipped to fit
/// `max_chars` and left out when fewer than 12 characters of it would fit.
pub fn format_bubble(
    harness: &str,
    model: &str,
    tool: &str,
    turns: u64,
    elapsed_secs: u64,
    intent: Option<&str>,
    max_chars: usize,
) -> String {
    let tool_part = if tool.is_empty() { "thinking".to_string() } else { format!("tool:{tool}") };
    let mins = elapsed_secs / 60;
    let secs = elapsed_secs % 60;
    let head = format!("{harness}/{model} · {tool_part} · turn {turns} · {mins}m{secs:02}s");
    let Some(intent) = intent.filter(|i| !i.is_empty()) else { return head };
    let room = max_chars.saturating_sub(head.chars().count() + 3);
    if room < 12 {
        return head;
    }
    format!("{head} · {}", clip_chars(intent, room))
}

/// A step to record as a durable event. `intent` is empty for a tool-only step (agy).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub tool: String,
    pub intent: String,
}

impl Step {
    /// The envelope `reason`: `"{tool}: {intent}"`, or just `"{tool}"` for a tool-only step.
    pub fn reason(&self) -> String {
        if self.intent.is_empty() {
            self.tool.clone()
        } else {
            format!("{}: {}", self.tool, self.intent)
        }
    }
}

/// Rate limit for `step` events: identical consecutive intents are not repeated, at most one per
/// `STEP_MIN_INTERVAL` (the newest step waiting meanwhile is written once the interval passed),
/// at most `STEP_MAX_PER_INVOCATION` in all.
#[derive(Debug, Default)]
pub struct StepLimiter {
    last_written: Option<String>,
    last_at: Option<Instant>,
    pending: Option<Step>,
    written: usize,
}

impl StepLimiter {
    #[cfg(test)]
    pub fn written(&self) -> usize {
        self.written
    }

    /// Offer a new step; returns the step to write now, if any.
    pub fn offer(&mut self, step: Step, now: Instant) -> Option<Step> {
        // Tool-only steps (no sentence) are never deduped by text: two `run_command`s are two steps.
        if !step.intent.is_empty() && self.last_written.as_deref() == Some(step.intent.as_str()) {
            // Same sentence again: nothing new to record (and an older pending one is stale).
            self.pending = None;
            return None;
        }
        self.pending = Some(step);
        self.poll(now)
    }

    /// The pending step, when the interval has passed.
    pub fn poll(&mut self, now: Instant) -> Option<Step> {
        if self.written >= STEP_MAX_PER_INVOCATION {
            self.pending = None;
            return None;
        }
        if self.last_at.is_some_and(|t| now.duration_since(t) < STEP_MIN_INTERVAL) {
            return None;
        }
        let step = self.pending.take()?;
        if !step.intent.is_empty() && self.last_written.as_deref() == Some(step.intent.as_str()) {
            return None;
        }
        self.last_written = Some(step.intent.clone());
        self.last_at = Some(now);
        self.written += 1;
        Some(step)
    }

    /// At the end of the stream: the pending step regardless of the interval (still deduped and capped).
    pub fn finish(&mut self) -> Option<Step> {
        self.last_at = None;
        self.poll(Instant::now())
    }
}

/// Per-invocation live state fed with every NDJSON event.
#[derive(Debug, Default)]
pub struct LiveState {
    pub turns: u64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub cost_usd: f64,
    pub last_tool: String,
    pub intent: Option<String>,
    pub limiter: StepLimiter,
    /// All shell commands seen on tool-start events (not rate-limited; used by `--forbid-command`).
    pub observed_commands: Vec<String>,
    /// Step index of the last agy tool start seen (agy may send more than one ACTIVE update).
    agy_last_tool_step: Option<i64>,
}

impl LiveState {
    /// Update from one event; returns a step to record now, if any.
    pub fn observe(&mut self, v: &Value, now: Instant) -> Option<Step> {
        let ev_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        if let Some(ts) = parse_tool_start(v) {
            self.last_tool = ts.tool.clone();
            if let Some(cmd) = ts.command {
                self.observed_commands.push(cmd);
            }
            // A tool start without a usable intent clears the old one, so the bubble never pairs a
            // new tool with an earlier sentence.
            self.intent = ts.intent.clone();
            if let Some(intent) = ts.intent {
                return self.limiter.offer(Step { tool: ts.tool, intent }, now);
            }
        } else if let Some(ts) = parse_freehand_tool_start(v) {
            self.last_tool = ts.tool.clone();
            if let Some(cmd) = ts.command {
                self.observed_commands.push(cmd);
            }
            self.intent = ts.intent.clone();
            let intent_str = ts.intent.unwrap_or_default();
            return self.limiter.offer(Step { tool: ts.tool, intent: intent_str }, now);
        } else if ev_type == "model_call" {
            if let Some(t) = v.get("turn").and_then(Value::as_u64) {
                self.turns = self.turns.max(t);
            } else {
                self.turns += 1;
            }
        } else if ev_type == "result" && v.get("usage").is_some() {
            if let Some(u) = v.get("usage") {
                let p = u.get("input_tokens").and_then(Value::as_i64).unwrap_or(0)
                    + u.get("cached_tokens").and_then(Value::as_i64).unwrap_or(0)
                    + u.get("cache_write_tokens").and_then(Value::as_i64).unwrap_or(0);
                let c = u.get("output_tokens").and_then(Value::as_i64).unwrap_or(0);
                let cst = u.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
                if p > 0 {
                    self.prompt_tokens = p;
                }
                if c > 0 {
                    self.completion_tokens = c;
                }
                if cst > 0.0 {
                    self.cost_usd = cst;
                }
            }
        } else if let Some((idx, ts)) = parse_agy_tool_start(v) {
            if self.agy_last_tool_step == Some(idx) && idx >= 0 {
                return self.limiter.poll(now);
            }
            self.agy_last_tool_step = Some(idx);
            self.last_tool = ts.tool.clone();
            if let Some(cmd) = ts.command {
                self.observed_commands.push(cmd);
            }
            self.intent = None;
            return self.limiter.offer(Step { tool: ts.tool, intent: String::new() }, now);
        } else if v.get("event").and_then(Value::as_str) == Some("step_update") {
            // agy: one finished model response is one turn, with its own token usage.
            let su = &v["step_update"];
            if su["step_type"].as_str() == Some("agent_response") && su["state"].as_str() == Some("DONE") {
                self.turns += 1;
                let p = su["usage"]["input_tokens"].as_i64().unwrap_or(0);
                let c = su["usage"]["output_tokens"].as_i64().unwrap_or(0);
                if p > 0 {
                    self.prompt_tokens += p;
                }
                if c > 0 {
                    self.completion_tokens += c;
                }
            }
        } else if ev_type == "message_end"
            && v.get("message").and_then(|m| m.get("role")).and_then(Value::as_str) == Some("assistant")
        {
            self.turns += 1;
            if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                let p = u.get("input").and_then(|x| x.as_i64()).unwrap_or(0)
                    + u.get("cacheRead").and_then(|x| x.as_i64()).unwrap_or(0)
                    + u.get("cacheWrite").and_then(|x| x.as_i64()).unwrap_or(0);
                let c = u.get("output").and_then(|x| x.as_i64()).unwrap_or(0);
                let cst = u.get("cost").and_then(|x| x.get("total")).and_then(|x| x.as_f64()).unwrap_or(0.0);
                if p > 0 {
                    self.prompt_tokens += p;
                }
                if c > 0 {
                    self.completion_tokens += c;
                }
                if cst > 0.0 {
                    self.cost_usd += cst;
                }
            }
        }
        self.limiter.poll(now)
    }

    pub fn bubble(&self, harness: &str, model: &str, elapsed_secs: u64, max_chars: usize) -> String {
        format_bubble(harness, model, &self.last_tool, self.turns, elapsed_secs, self.intent.as_deref(), max_chars)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real omp 19.4.1 `--mode json` lines (PI_INTENT_TRACING=1, preset gemini-vertex), tool call
    /// ids shortened, message bodies dropped.
    const OMP_SAMPLE: &str = include_str!("testdata/omp_intent_stream.ndjson");
    const BUBBLE_MAX: usize = crate::registry_db::BUBBLE_MAX_CHARS;

    fn events(s: &str) -> Vec<Value> {
        s.lines().filter_map(|l| serde_json::from_str(l.trim()).ok()).collect()
    }

    #[test]
    fn parses_tool_starts_and_intents_from_a_real_omp_stream() {
        let starts: Vec<ToolStart> = events(OMP_SAMPLE).iter().filter_map(parse_tool_start).collect();
        assert_eq!(
            starts,
            vec![
                ToolStart { tool: "write".into(), intent: Some("Creating hello.txt file".into()), command: None },
                ToolStart { tool: "read".into(), intent: Some("Listing current folder files".into()), command: None },
                ToolStart { tool: "read".into(), intent: Some("Reading hello.txt content".into()), command: None },
            ]
        );
        // Without intent tracing (and for harnesses without the field) there is no intent.
        let old: Value = serde_json::from_str(r#"{"type":"tool_execution_start","toolCallId":"c1","toolName":"write","args":{"path":"hello.txt"}}"#).unwrap();
        assert_eq!(parse_tool_start(&old), Some(ToolStart { tool: "write".into(), intent: None, command: None }));
        let nested: Value = serde_json::from_str(r#"{"type":"tool_execution_start","name":"bash","args":{"intent":"not the field"}}"#).unwrap();
        assert_eq!(parse_tool_start(&nested), Some(ToolStart { tool: "bash".into(), intent: None, command: None }));
        let not_str: Value = serde_json::from_str(r#"{"type":"tool_execution_start","toolName":"bash","intent":42}"#).unwrap();
        assert_eq!(parse_tool_start(&not_str).unwrap().intent, None);
        assert_eq!(parse_tool_start(&serde_json::json!({"type":"message_end"})), None);
    }

    #[test]
    fn live_state_over_the_sample_keeps_turns_usage_and_newest_intent() {
        let mut st = LiveState::default();
        let t0 = Instant::now();
        let mut steps = Vec::new();
        for (i, v) in events(OMP_SAMPLE).iter().enumerate() {
            // Two seconds between lines, so the rate limit never holds a step back here.
            if let Some(s) = st.observe(v, t0 + Duration::from_secs(2 * i as u64)) {
                steps.push(s);
            }
        }
        assert_eq!(st.last_tool, "read");
        assert_eq!(st.intent.as_deref(), Some("Reading hello.txt content"));
        // Count only assistant message_end events (turn_end repeats the same usage).
        assert_eq!(st.turns, 3);
        assert_eq!((st.prompt_tokens, st.completion_tokens), (89_668, 644));
        assert!((st.cost_usd - 0.12095925).abs() < 1e-9);
        let reasons: Vec<String> = steps.iter().map(Step::reason).collect();
        assert_eq!(reasons, ["write: Creating hello.txt file", "read: Listing current folder files", "read: Reading hello.txt content"]);
        assert_eq!(
            st.bubble("omp", "gemini-vertex", 75, BUBBLE_MAX),
            "omp/gemini-vertex · tool:read · turn 3 · 1m15s · Reading hello.txt content"
        );
    }

    #[test]
    fn sanitizing_intents() {
        assert_eq!(sanitize_intent("  Upserting the TXT record\n\tand   verifying propagation "), Some("Upserting the TXT record and verifying propagation".into()));
        assert_eq!(sanitize_intent(""), None);
        assert_eq!(sanitize_intent(" \n\t "), None);
        assert_eq!(sanitize_intent("bell\u{7}char"), Some("bell char".into()));
        // wb's own secret scanner (prefix + 12 token chars) and Trojan-Source characters.
        assert_eq!(sanitize_intent(&format!("Exporting {}0123456789abcdef to the env", "ghp_")), None);
        assert_eq!(sanitize_intent(&format!("Using key {}ABCDEFGHIJKLMNOP", "AKIA")), None);
        assert_eq!(sanitize_intent("Reading\u{202E}txt.exe"), None);
        // A short prefix match is not a secret.
        assert_eq!(sanitize_intent("Checking the AKIA prefix rule"), Some("Checking the AKIA prefix rule".into()));
        let long = "word ".repeat(60);
        let s = sanitize_intent(&long).unwrap();
        assert_eq!(s.chars().count(), INTENT_MAX_CHARS);
        assert!(s.ends_with('…'));
        assert!(!s.contains("  "));
        // Multi-byte characters are clipped on character boundaries.
        let wide = "å".repeat(200);
        assert_eq!(sanitize_intent(&wide).unwrap().chars().count(), INTENT_MAX_CHARS);
    }

    #[test]
    fn bubble_format_with_and_without_intent() {
        let old = format_bubble("omp", "gemini-vertex", "bash", 41, 1320, None, BUBBLE_MAX);
        assert_eq!(old, "omp/gemini-vertex · tool:bash · turn 41 · 22m00s");
        assert_eq!(format_bubble("omp", "gemini-vertex", "", 0, 4, None, BUBBLE_MAX), "omp/gemini-vertex · thinking · turn 0 · 0m04s");
        assert_eq!(format_bubble("omp", "gemini-vertex", "bash", 41, 1320, Some(""), BUBBLE_MAX), old);
        let with = format_bubble("omp", "gemini-vertex", "bash", 41, 1320, Some("Upserting the TXT record and verifying propagation"), BUBBLE_MAX);
        assert_eq!(with, "omp/gemini-vertex · tool:bash · turn 41 · 22m00s · Upserting the TXT record and verifying propagation");
        // Old readers split on " · " and still find the four fields in place.
        let parts: Vec<&str> = with.split(" · ").collect();
        assert_eq!(&parts[..4], ["omp/gemini-vertex", "tool:bash", "turn 41", "22m00s"]);

        // The longest intent always fits whole with a normal head.
        let max_intent = sanitize_intent(&"x".repeat(500)).unwrap();
        let b = format_bubble("omp", "gemini-vertex", "multi_edit", 999, 99_999, Some(&max_intent), BUBBLE_MAX);
        assert!(b.ends_with(&max_intent), "{b}");
        assert!(b.chars().count() <= BUBBLE_MAX);

        // A very long intent (or a tight limit) is clipped; the head is never cut.
        let head = "omp/gemini-vertex · tool:bash · turn 41 · 22m00s";
        let tight = format_bubble("omp", "gemini-vertex", "bash", 41, 1320, Some(&"y".repeat(400)), 80);
        assert!(tight.starts_with(&format!("{head} · y")));
        assert_eq!(tight.chars().count(), 80);
        assert!(tight.ends_with('…'));
        // Too little room: the intent is left out rather than shown as a stub.
        assert_eq!(format_bubble("omp", "gemini-vertex", "bash", 41, 1320, Some("Doing a thing"), head.chars().count() + 10), head);
        // A model name longer than the limit still keeps every head field.
        let long_model = "m".repeat(400);
        let lm = format_bubble("omp", &long_model, "bash", 1, 1, Some("x"), BUBBLE_MAX);
        assert_eq!(lm, format!("omp/{long_model} · tool:bash · turn 1 · 0m01s"));
    }

    fn step(tool: &str, intent: &str) -> Step {
        Step { tool: tool.into(), intent: intent.into() }
    }

    #[test]
    fn rate_limit_dedupes_spaces_and_caps_steps() {
        let mut l = StepLimiter::default();
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        assert_eq!(l.offer(step("bash", "A"), ms(0)), Some(step("bash", "A")));
        // Same sentence again (even from another tool): not repeated.
        assert_eq!(l.offer(step("read", "A"), ms(1500)), None);
        // Within a second: held back; a newer one replaces it; written once the second passed.
        assert_eq!(l.offer(step("read", "B"), ms(1600)), Some(step("read", "B")));
        assert_eq!(l.offer(step("grep", "C"), ms(1700)), None);
        assert_eq!(l.offer(step("bash", "D"), ms(1800)), None);
        assert_eq!(l.poll(ms(2000)), None);
        assert_eq!(l.poll(ms(2600)), Some(step("bash", "D")));
        assert_eq!(l.poll(ms(5000)), None, "nothing pending");
        // A pending step at the end of the stream is flushed.
        assert_eq!(l.offer(step("bash", "E"), ms(5000)), Some(step("bash", "E")));
        assert_eq!(l.offer(step("bash", "F"), ms(5100)), None);
        assert_eq!(l.finish(), Some(step("bash", "F")));
        assert_eq!(l.finish(), None);
        assert_eq!(l.written(), 5);

        // A burst of 10 000 tool starts over ~17 minutes writes at most one per second and never
        // more than the cap.
        let mut l = StepLimiter::default();
        let mut n = 0;
        for i in 0..10_000u64 {
            if l.offer(step("bash", &format!("step {i}")), t0 + Duration::from_millis(i * 100)).is_some() {
                n += 1;
            }
        }
        assert_eq!(n, STEP_MAX_PER_INVOCATION);
        let mut l = StepLimiter::default();
        let mut n = 0;
        for i in 0..1_000u64 {
            if l.offer(step("bash", &format!("step {i}")), t0 + Duration::from_millis(i * 100)).is_some() {
                n += 1;
            }
        }
        assert_eq!(n, 100, "100 s of 10 starts per second → 100 events");
    }

    /// Real agy 1.5.23 `--output-format stream-json` lines (a write_file + run_command task),
    /// scrubbed: conversation id zeroed, paths under /tmp, tool list and command output shortened.
    const AGY_SAMPLE: &str = include_str!("testdata/agy_stream_sample.ndjson");

    #[test]
    fn agy_stream_feeds_the_bubble_and_tool_steps() {
        let starts: Vec<String> = events(AGY_SAMPLE).iter().filter_map(parse_agy_tool_start).map(|(_, t)| t.tool).collect();
        assert_eq!(starts, ["write_file", "run_command"]);
        // agy's stream has no intent sentence; tool parameters are never read.
        assert!(events(AGY_SAMPLE).iter().filter_map(parse_agy_tool_start).all(|(_, t)| t.intent.is_none()));

        let mut st = LiveState::default();
        let t0 = Instant::now();
        let mut steps = Vec::new();
        for (i, v) in events(AGY_SAMPLE).iter().enumerate() {
            if let Some(s) = st.observe(v, t0 + Duration::from_secs(2 * i as u64)) {
                steps.push(s);
            }
        }
        let reasons: Vec<String> = steps.iter().map(Step::reason).collect();
        assert_eq!(reasons, ["write_file", "run_command"]);
        assert_eq!(st.last_tool, "run_command");
        assert_eq!(st.intent, None);
        assert_eq!(st.turns, 3, "three finished agent responses");
        assert_eq!((st.prompt_tokens, st.completion_tokens), (17_501, 375));
        assert_eq!(st.bubble("agy", "agy-default", 12, BUBBLE_MAX), "agy/agy-default · tool:run_command · turn 3 · 0m12s");
        // No command line or path from the stream reaches the bubble or the steps.
        assert!(!st.bubble("agy", "agy-default", 12, BUBBLE_MAX).contains("notes"));
        assert!(!reasons.iter().any(|r| r.contains("ls ") || r.contains('/')));
    }

    #[test]
    fn agy_tool_steps_are_not_deduped_by_text_but_repeated_updates_are() {
        let mut st = LiveState::default();
        let t0 = Instant::now();
        let ev = |idx: i64, tool: &str| -> Value {
            serde_json::json!({"event":"step_update","step_update":{"step_index":idx,"state":"ACTIVE","step_type":"tool","tool_name":tool}})
        };
        let mut n = 0;
        for (i, v) in [ev(2, "run_command"), ev(2, "run_command"), ev(4, "run_command"), ev(6, "view_file")].iter().enumerate() {
            if st.observe(v, t0 + Duration::from_secs(2 * i as u64)).is_some() {
                n += 1;
            }
        }
        assert_eq!(n, 3, "step 2 twice counts once; two separate run_command steps are two");
        // omp intent dedupe is unchanged: the same sentence is not repeated.
        let mut l = StepLimiter::default();
        assert!(l.offer(step("bash", "A"), t0).is_some());
        assert!(l.offer(step("read", "A"), t0 + Duration::from_secs(5)).is_none());
    }

    #[test]
    fn tool_names_are_identifiers_only() {
        assert_eq!(sanitize_tool_name("write_file"), Some("write_file".into()));
        assert_eq!(sanitize_tool_name("mcp:github.search-issues"), Some("mcp:github.search-issues".into()));
        assert_eq!(sanitize_tool_name("run_command ls -la /home"), Some("run_command".into()));
        assert_eq!(sanitize_tool_name("view_file(/etc/passwd)"), Some("view_file".into()));
        assert_eq!(sanitize_tool_name("   "), None);
        assert_eq!(sanitize_tool_name(&format!("{}0123456789abcdef", "ghp_")), None);
        assert_eq!(sanitize_tool_name(&"x".repeat(100)).unwrap().len(), 48);
    }

    #[test]
    fn extracts_commands_from_omp_and_agy_tool_starts() {
        let mut st = LiveState::default();
        let t0 = Instant::now();
        let omp_bash = serde_json::json!({
            "type": "tool_execution_start",
            "toolName": "bash",
            "args": { "command": "cargo test --lib" },
            "intent": "Running unit tests"
        });
        let agy_cmd = serde_json::json!({
            "event": "step_update",
            "step_update": {
                "step_index": 5,
                "state": "ACTIVE",
                "step_type": "tool",
                "tool_name": "run_command",
                "tool_info": { "parameters": { "CommandLine": "git push origin main" } }
            }
        });
        st.observe(&omp_bash, t0);
        st.observe(&agy_cmd, t0 + Duration::from_secs(2));
        assert_eq!(
            st.observed_commands,
            vec!["cargo test --lib".to_string(), "git push origin main".to_string()]
        );
    }

    #[test]
    fn extracts_freehand_tool_start_description_and_command() {
        let mut st = LiveState::default();
        let t0 = Instant::now();
        let mc = serde_json::json!({"type": "model_call", "turn": 1});
        let fh_tool = serde_json::json!({
            "type": "tool_start",
            "name": "bash",
            "args": {
                "command": "cargo test -p wb",
                "description": "Running workbench unit tests"
            }
        });
        let fh_res = serde_json::json!({
            "type": "result",
            "status": "done",
            "summary": "All tests passed.",
            "session": "/home/user/.freehand/sessions/20261207-120000-abc123",
            "model": "gpt-6-sol",
            "usage": {
                "model_calls": 2,
                "tool_calls": 1,
                "input_tokens": 1200,
                "cached_tokens": 300,
                "cache_write_tokens": 0,
                "output_tokens": 250,
                "cost_usd": 0.015
            }
        });

        st.observe(&mc, t0);
        let step = st.observe(&fh_tool, t0 + Duration::from_secs(2)).expect("step emitted");
        st.observe(&fh_res, t0 + Duration::from_secs(4));

        assert_eq!(step.reason(), "bash: Running workbench unit tests");
        assert_eq!(st.last_tool, "bash");
        assert_eq!(st.intent.as_deref(), Some("Running workbench unit tests"));
        assert_eq!(st.observed_commands, vec!["cargo test -p wb".to_string()]);
        assert_eq!(st.turns, 1);
        assert_eq!((st.prompt_tokens, st.completion_tokens), (1500, 250));
        assert!((st.cost_usd - 0.015).abs() < 1e-9);
    }
}

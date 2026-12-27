//! Drives Claude Code with `--input-format stream-json --output-format stream-json` and
//! `--permission-prompt-tool stdio`, routing every permission request and structured question
//! through Eva's [`TurnHost`].

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use eva_acp::{Field, Form, Usage};
use serde_json::{json, Map, Value};

use crate::catalog::Agent;
use crate::probe::SignIn;
use crate::process::{
    end_tree, hide_console_window, is_plan_limit, is_sign_in_error, name_of_claude, one_line,
    signed_out, step_from_claude,
};
use crate::turn::{
    ClaudeTurnRequest, ErrorKind, ImageBlock, TurnError, TurnHost, TurnNotice, TurnOutcome,
    TurnUpdate,
};
use crate::words::{claude_file_path, claude_step_summary, is_new_file};

const SILENCE: Duration = Duration::from_secs(300);
const INIT_WAIT: Duration = Duration::from_secs(30);
const STOPS: Duration = Duration::from_secs(3);
const LOGGED: usize = 8_192;

struct PendingApproval {
    request_id: String,
    tool_use_id: Option<String>,
    input: Value,
    is_question: bool,
    gone: Arc<AtomicBool>,
    answer: mpsc::Receiver<ApprovalReply>,
}

enum ApprovalReply {
    Step { allow: bool, by_hand: bool },
    Question(Option<Map<String, Value>>),
}

pub(crate) fn run_turn(
    req: ClaudeTurnRequest<'_>,
    host: Arc<dyn TurnHost>,
    emit: &mut dyn FnMut(TurnUpdate),
) -> Result<TurnOutcome, TurnError> {
    let mut argv = vec![
        "-p".to_string(),
        "--input-format".to_string(),
        "stream-json".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--verbose".to_string(),
        "--include-partial-messages".to_string(),
        "--permission-prompt-tool".to_string(),
        "stdio".to_string(),
    ];
    // Always pass an explicit permission mode so a user's `defaultMode` setting in Claude Code
    // (acceptEdits, auto, bypassPermissions) never overrides Eva.
    argv.push("--permission-mode".into());
    argv.push(if req.only_looks { "plan" } else { "default" }.into());
    if let Some(model) = req.model.map(str::trim).filter(|m| !matches!(*m, "" | "default")) {
        argv.push("--model".into());
        argv.push(model.into());
    }
    if let Some(effort) = req.effort.map(str::trim).filter(|e| !matches!(*e, "" | "default")) {
        argv.push("--effort".into());
        argv.push(effort.into());
    }
    if let Some(session_id) = req.resume_session.map(str::trim).filter(|s| !s.is_empty()) {
        argv.push("--resume".into());
        argv.push(session_id.into());
    }
    if let Some(data_dir) = req.data_dir {
        if let Some(found) = eva_trust::leave_out(data_dir, eva_trust::Tool::Claude, req.folder, &mut argv)
            .map_err(|why| TurnError::new(ErrorKind::Failed, why))?
        {
            emit(TurnUpdate::Doing(eva_trust::left_out(&found)));
        }
    }

    let mut cmd = Command::new(req.bin);
    hide_console_window(&mut cmd);
    cmd.args(&argv)
        .current_dir(req.folder)
        .env_remove("EVA_API_BEARER_TOKEN")
        .env(eva_worklevel::STARTED_BY_EVA_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);

    emit(TurnUpdate::Doing("Starting Claude Code".into()));
    let mut child = cmd
        .spawn()
        .map_err(|e| TurnError::new(ErrorKind::Failed, format!("Claude Code did not start: {e}")))?;
    let pid = child.id();
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let (line_tx, line_rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in stdout
            .into_iter()
            .flat_map(|out| BufReader::new(out).split(b'\n'))
            .map_while(Result::ok)
        {
            if line_tx
                .send(Some(String::from_utf8_lossy(&line).into_owned()))
                .is_err()
            {
                return;
            }
        }
        let _ = line_tx.send(None);
    });
    let stderr_log = Arc::new(Mutex::new(String::new()));
    let kept = Arc::clone(&stderr_log);
    std::thread::spawn(move || {
        for line in stderr
            .into_iter()
            .flat_map(|err| BufReader::new(err).split(b'\n'))
            .map_while(Result::ok)
        {
            let mut buf = kept.lock().unwrap_or_else(|p| p.into_inner());
            if buf.len() < LOGGED {
                if !buf.is_empty() {
                    buf.push('\n');
                }
                buf.push_str(&String::from_utf8_lossy(&line));
            }
        }
    });

    if let Some(input) = &mut stdin {
        let _ = write_json(
            input,
            &json!({
                "type": "control_request",
                "request_id": "eva-0",
                "request": { "subtype": "initialize" }
            }),
        );
    }

    let mut prompt_sent = false;
    let mut session_id = req.resume_session.unwrap_or("").to_string();
    let mut model_used = req
        .model
        .filter(|m| !m.is_empty())
        .map(|m| format!("claude/{m}"))
        .unwrap_or_else(|| "claude".into());
    let mut answer = String::new();
    let mut streamed_any_delta = false;
    let mut active_tools: HashMap<String, (&'static str, String, bool)> = HashMap::new();
    let mut seen_requests: BTreeSet<String> = BTreeSet::new();
    let mut pending: Option<PendingApproval> = None;
    let mut queued_requests: VecDeque<Value> = VecDeque::new();
    let mut usage: Option<Usage> = None;
    let mut last_context_used: u64 = 0;
    let mut notices: Vec<TurnNotice> = Vec::new();
    let mut rate_limit_events: Vec<Value> = Vec::new();
    let mut terminal_error: Option<String> = None;
    let mut saw_result = false;
    let mut alive = Instant::now();
    let started = Instant::now();
    let mut stopping: Option<Instant> = None;
    let mut allowed_by_hand_tools: BTreeSet<String> = BTreeSet::new();

    let send_user = |stdin: &mut Option<ChildStdin>, prompt: &str, images: &[ImageBlock]| -> Result<(), String> {
        let Some(input) = stdin else { return Err("Claude Code closed its input.".into()) };
        let content = if images.is_empty() {
            json!(prompt)
        } else {
            let mut blocks: Vec<Value> = images
                .iter()
                .map(|img| {
                    json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": img.mime_type,
                            "data": img.data_base64
                        }
                    })
                })
                .collect();
            blocks.push(json!({"type": "text", "text": prompt}));
            Value::Array(blocks)
        };
        write_json(
            input,
            &json!({
                "type": "user",
                "message": { "role": "user", "content": content }
            }),
        )
    };

    let finish_child = |stdin: &mut Option<ChildStdin>, child: &mut std::process::Child| {
        *stdin = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(15));
        }
        end_tree(pid);
        let _ = child.kill();
        let _ = child.wait();
    };

    loop {
        if req.cancel.load(Ordering::Relaxed) && stopping.is_none() {
            stopping = Some(Instant::now());
            if let Some(p) = pending.take() {
                p.gone.store(true, Ordering::Relaxed);
                if let Some(input) = &mut stdin {
                    let _ = send_control_deny(input, &p.request_id, "Cancelled by user.");
                }
            }
            for q in queued_requests.drain(..) {
                if let (Some(id), Some(input)) = (q["request_id"].as_str(), stdin.as_mut()) {
                    let _ = send_control_deny(input, id, "Cancelled by user.");
                }
            }
            if let Some(input) = &mut stdin {
                let _ = write_json(
                    input,
                    &json!({
                        "type": "control_request",
                        "request_id": "eva-interrupt",
                        "request": { "subtype": "interrupt" }
                    }),
                );
            }
            stdin = None;
        }
        if stopping.is_some_and(|at| at.elapsed() > STOPS) {
            break;
        }

        host.tick();

        if let Some(reply) = pending.as_ref().and_then(|p| p.answer.try_recv().ok()) {
            let done = pending.take().unwrap();
            let response = match reply {
                ApprovalReply::Step { allow: true, by_hand } => {
                    if by_hand {
                        if let Some(tool_use_id) = done.tool_use_id {
                            allowed_by_hand_tools.insert(tool_use_id);
                        }
                    }
                    json!({"behavior": "allow", "updatedInput": done.input})
                }
                ApprovalReply::Step { allow: false, .. } => {
                    json!({"behavior": "deny", "message": "This step was not allowed. Do not retry it."})
                }
                ApprovalReply::Question(Some(answers)) if done.is_question => {
                    let mut updated = done.input.clone();
                    let formatted = format_claude_answers(answers);
                    if let Some(obj) = updated.as_object_mut() {
                        obj.insert("answers".into(), Value::Object(formatted));
                    }
                    json!({"behavior": "allow", "updatedInput": updated})
                }
                ApprovalReply::Question(_) => {
                    json!({"behavior": "deny", "message": "No answer was given."})
                }
            };
            if let Some(input) = &mut stdin {
                let _ = write_json(
                    input,
                    &json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "success",
                            "request_id": done.request_id,
                            "response": response
                        }
                    }),
                );
            }
            alive = Instant::now();
        }

        if pending.is_none() && stopping.is_none() {
            if let Some(frame) = queued_requests.pop_front() {
                pending = start_control_request(
                    frame,
                    req.folder,
                    Arc::clone(&host),
                    &mut stdin,
                    emit,
                );
            }
        }

        match line_rx.recv_timeout(Duration::from_millis(40)) {
            Ok(Some(raw)) => {
                alive = Instant::now();
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(trimmed) else { continue };
                let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "control_response" => {
                        if !prompt_sent && v["response"]["request_id"] == "eva-0" {
                            if v["response"]["subtype"] == "error" {
                                let msg = v["response"]["error"]
                                    .as_str()
                                    .unwrap_or("Claude Code failed to initialize.");
                                terminal_error = Some(msg.into());
                                break;
                            }
                            if let Err(why) = send_user(&mut stdin, req.prompt, req.images) {
                                terminal_error = Some(why);
                                break;
                            }
                            prompt_sent = true;
                            emit(TurnUpdate::Doing("Answering with Claude Code".into()));
                        }
                    }
                    "control_request" => {
                        let Some(id) = v.get("request_id").and_then(Value::as_str) else { continue };
                        if !seen_requests.insert(id.to_string()) {
                            continue;
                        }
                        if stopping.is_some() {
                            if let Some(input) = &mut stdin {
                                let _ = send_control_deny(input, id, "Cancelled by user.");
                            }
                            continue;
                        }
                        queued_requests.push_back(v);
                    }
                    "system" => {
                        // Do NOT send the user message on `system` lines: user hooks emit
                        // `system` frames before `initialize` finishes.
                        if let Some(sid) = v.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            session_id = sid.to_string();
                        }
                        if let Some(m) = v.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            model_used = format!("claude/{m}");
                        }
                    }
                    "rate_limit_event" => {
                        rate_limit_events.push(v.clone());
                        emit(TurnUpdate::RateLimit(v));
                    }
                    "stream_event" => {
                        let Some(ev) = v.get("event") else { continue };
                        match ev.get("type").and_then(Value::as_str).unwrap_or("") {
                            "content_block_delta" => {
                                if let Some(delta) = ev.get("delta") {
                                    match delta.get("type").and_then(Value::as_str).unwrap_or("") {
                                        "text_delta" => {
                                            if let Some(t) = delta.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                                                streamed_any_delta = true;
                                                answer.push_str(t);
                                                emit(TurnUpdate::Text(t.to_string()));
                                            }
                                        }
                                        "thinking_delta" => {
                                            if let Some(t) = delta
                                                .get("thinking")
                                                .or_else(|| delta.get("text"))
                                                .and_then(Value::as_str)
                                                .filter(|t| !t.is_empty())
                                            {
                                                emit(TurnUpdate::Thought(t.to_string()));
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                            "content_block_start" => {
                                if let Some(cb) = ev.get("content_block") {
                                    if cb.get("type").and_then(Value::as_str) == Some("tool_use") {
                                        let raw_name = cb.get("name").and_then(Value::as_str).unwrap_or("tool");
                                        let tool = name_of_claude(raw_name);
                                        let id = cb.get("id").and_then(Value::as_str).unwrap_or(raw_name).to_string();
                                        let input = cb.get("input").or_else(|| cb.get("arguments"));
                                        let new_file = claude_file_path(input)
                                            .is_some_and(|p| is_new_file(p, req.folder));
                                        let summary = claude_step_summary(raw_name, input, req.folder, new_file);
                                        active_tools.insert(id.clone(), (tool, summary.clone(), new_file));
                                        emit(TurnUpdate::StepStarted { id, tool, summary });
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    "assistant" => {
                        if let Some(sid) = v.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            session_id = sid.to_string();
                        }
                        let Some(msg) = v.get("message") else { continue };
                        if let Some(m) = msg.get("model").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            model_used = format!("claude/{m}");
                        }
                        if let Some(u) = msg.get("usage") {
                            let used = u["input_tokens"].as_u64().unwrap_or(0)
                                + u["cache_creation_input_tokens"].as_u64().unwrap_or(0)
                                + u["cache_read_input_tokens"].as_u64().unwrap_or(0)
                                + u["output_tokens"].as_u64().unwrap_or(0);
                            if used > 0 {
                                last_context_used = used;
                            }
                        }
                        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
                            for b in blocks {
                                match b.get("type").and_then(Value::as_str).unwrap_or("") {
                                    "text" if !streamed_any_delta => {
                                        if let Some(t) = b.get("text").and_then(Value::as_str).filter(|t| !t.is_empty()) {
                                            if !answer.is_empty() && !answer.ends_with('\n') {
                                                answer.push_str("\n\n");
                                                emit(TurnUpdate::Text("\n\n".into()));
                                            }
                                            answer.push_str(t);
                                            emit(TurnUpdate::Text(t.to_string()));
                                        }
                                    }
                                    "thinking" if !streamed_any_delta => {
                                        if let Some(t) = b
                                            .get("thinking")
                                            .or_else(|| b.get("text"))
                                            .and_then(Value::as_str)
                                            .filter(|t| !t.is_empty())
                                        {
                                            emit(TurnUpdate::Thought(t.to_string()));
                                        }
                                    }
                                    "tool_use" => {
                                        let raw_name = b.get("name").and_then(Value::as_str).unwrap_or("tool");
                                        let tool = name_of_claude(raw_name);
                                        let id = b.get("id").and_then(Value::as_str).unwrap_or(raw_name).to_string();
                                        let input = b.get("input").or_else(|| b.get("arguments"));
                                        let prev = active_tools.get(&id).map(|(_, _, nf)| *nf);
                                        let new_file = match prev {
                                            Some(true) => true,
                                            _ => claude_file_path(input)
                                                .is_some_and(|p| is_new_file(p, req.folder)),
                                        };
                                        let summary = claude_step_summary(raw_name, input, req.folder, new_file);
                                        let existed = active_tools.insert(id.clone(), (tool, summary.clone(), new_file)).is_some();
                                        if existed {
                                            emit(TurnUpdate::StepChanged { id, tool, summary });
                                        } else {
                                            emit(TurnUpdate::StepStarted { id, tool, summary });
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        streamed_any_delta = false;
                    }
                    "user" => {
                        let Some(blocks) = v
                            .get("message")
                            .and_then(|m| m.get("content"))
                            .and_then(Value::as_array)
                        else {
                            continue;
                        };
                        for b in blocks {
                            if b.get("type").and_then(Value::as_str) == Some("tool_result") {
                                let id = b.get("tool_use_id").and_then(Value::as_str).unwrap_or("tool");
                                let failed = b.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                                let output = b
                                    .get("content")
                                    .and_then(|c| c.as_str().map(str::to_string).or_else(|| Some(c.to_string())))
                                    .unwrap_or_default();
                                let (tool, summary, _) = active_tools
                                    .remove(id)
                                    .unwrap_or(("tool", "tool".into(), false));
                                emit(TurnUpdate::StepFinished {
                                    id: id.to_string(),
                                    tool,
                                    summary,
                                    failed,
                                    output,
                                    allowed_by_hand: allowed_by_hand_tools.remove(id),
                                });
                            }
                        }
                    }
                    "result" => {
                        saw_result = true;
                        if let Some(sid) = v.get("session_id").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                            session_id = sid.to_string();
                        }
                        let u = v.get("usage");
                        let input_tokens = u.and_then(|u| u["input_tokens"].as_u64()).unwrap_or(0);
                        let cached_write_tokens = u
                            .and_then(|u| u["cache_creation_input_tokens"].as_u64())
                            .unwrap_or(0);
                        let cached_read_tokens = u
                            .and_then(|u| u["cache_read_input_tokens"].as_u64())
                            .unwrap_or(0);
                        let output_tokens = u.and_then(|u| u["output_tokens"].as_u64()).unwrap_or(0);
                        let cost = v
                            .get("total_cost_usd")
                            .and_then(Value::as_f64)
                            .filter(|c| c.is_finite() && *c > 0.0)
                            .map(|c| (c, "USD".to_string()));
                        let size = v
                            .get("modelUsage")
                            .and_then(Value::as_object)
                            .and_then(|map| {
                                map.values()
                                    .filter_map(|entry| entry["contextWindow"].as_u64())
                                    .find(|w| *w > 0)
                            })
                            .unwrap_or(0);
                        let used = if last_context_used > 0 {
                            last_context_used
                        } else {
                            input_tokens + cached_write_tokens + cached_read_tokens + output_tokens
                        };
                        if cost.is_some()
                            || input_tokens > 0
                            || cached_write_tokens > 0
                            || cached_read_tokens > 0
                            || output_tokens > 0
                        {
                            usage = Some(Usage {
                                used,
                                size,
                                cost,
                                input_tokens,
                                output_tokens,
                                cached_read_tokens,
                                cached_write_tokens,
                            });
                        }
                        let is_err = v.get("is_error").and_then(Value::as_bool).unwrap_or(false)
                            || v.get("subtype").and_then(Value::as_str) == Some("error");
                        if is_err {
                            let msg = v
                                .get("result")
                                .or_else(|| v.get("error"))
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Claude Code returned an error.");
                            terminal_error = Some(msg.to_string());
                        } else if answer.trim().is_empty() {
                            if let Some(res) = v.get("result").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                                answer.push_str(res);
                                emit(TurnUpdate::Text(res.to_string()));
                            }
                        }
                        break;
                    }
                    "error" => {
                        let msg = v
                            .get("error")
                            .and_then(|e| e.as_str().or_else(|| e.get("message").and_then(Value::as_str)))
                            .or_else(|| v.get("message").and_then(Value::as_str))
                            .unwrap_or("Claude Code returned an error.");
                        terminal_error = Some(msg.to_string());
                        break;
                    }
                    _ => {}
                }
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !prompt_sent && started.elapsed() > INIT_WAIT {
                    terminal_error = Some("Claude Code started and then did not answer.".into());
                    break;
                }
                if pending.is_none() && stopping.is_none() && alive.elapsed() > SILENCE {
                    terminal_error = Some(format!(
                        "Claude Code said nothing for {} minutes, so Eva stopped it.",
                        SILENCE.as_secs() / 60
                    ));
                    break;
                }
            }
        }
    }

    if let Some(p) = pending.take() {
        p.gone.store(true, Ordering::Relaxed);
    }
    finish_child(&mut stdin, &mut child);
    host.tick();
    notices.extend(host.drain_notices());

    if stopping.is_some() {
        return Ok(TurnOutcome {
            answer,
            model_used,
            session: session_id,
            cancelled: true,
            usage,
            notices,
            rate_limit_events,
            stop_reason: "cancelled".into(),
        });
    }

    let stderr_text = stderr_log.lock().unwrap_or_else(|p| p.into_inner()).trim().to_string();
    if let Some(err) = terminal_error {
        return Err(classify_claude_error(req.bin, &*host, &err, &stderr_text));
    }
    if !saw_result && answer.trim().is_empty() {
        let detail = if stderr_text.is_empty() {
            "Claude Code ended before its answer was complete.".to_string()
        } else {
            format!(
                "Claude Code ended before its answer was complete: {}",
                one_line(&stderr_text, 300)
            )
        };
        return Err(classify_claude_error(req.bin, &*host, &detail, &stderr_text));
    }

    host.note_sign_in(req.bin, SignIn::Yes);
    if let Some(u) = &usage {
        emit(TurnUpdate::Usage(u.clone()));
    }
    Ok(TurnOutcome {
        answer,
        model_used,
        session: session_id,
        cancelled: false,
        usage,
        notices,
        rate_limit_events,
        stop_reason: "end_turn".into(),
    })
}

fn classify_claude_error(bin: &Path, host: &dyn TurnHost, msg: &str, stderr: &str) -> TurnError {
    let combined = format!("{msg}\n{stderr}");
    if is_sign_in_error(Agent::Claude, &combined) {
        host.note_sign_in(bin, SignIn::No);
        return TurnError::new(ErrorKind::SignIn, signed_out(Agent::Claude));
    }
    if is_plan_limit(&combined) {
        return TurnError::new(
            ErrorKind::PlanLimit,
            format!("Your Claude Code plan limit is reached: {}", one_line(msg, 300)),
        );
    }
    TurnError::new(ErrorKind::Failed, format!("Claude Code: {}", one_line(msg, 400)))
}

fn start_control_request(
    frame: Value,
    folder: &Path,
    host: Arc<dyn TurnHost>,
    stdin: &mut Option<ChildStdin>,
    emit: &mut dyn FnMut(TurnUpdate),
) -> Option<PendingApproval> {
    let request_id = frame.get("request_id")?.as_str()?.to_string();
    let req = frame.get("request")?;
    if req.get("subtype").and_then(Value::as_str) != Some("can_use_tool") {
        if let Some(input) = stdin {
            let _ = send_control_deny(input, &request_id, "Unsupported control request.");
        }
        return None;
    }
    let tool_name = req.get("tool_name").and_then(Value::as_str).unwrap_or("tool");
    let tool_use_id = req.get("tool_use_id").and_then(Value::as_str).map(str::to_string);
    let input = req.get("input").cloned().unwrap_or(Value::Object(Map::new()));
    let gone = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();

    if tool_name.eq_ignore_ascii_case("AskUserQuestion") {
        if !host.supports_forms() {
            if let Some(out) = stdin {
                let _ = send_control_deny(out, &request_id, "Questions are not available here.");
            }
            return None;
        }
        let form = claude_question_form(&request_id, &input);
        emit(TurnUpdate::Doing("Waiting for your answers".into()));
        let gone_worker = Arc::clone(&gone);
        std::thread::spawn(move || {
            let filled = host.ask_form(&form, Agent::Claude.label(), gone_worker);
            let _ = tx.send(ApprovalReply::Question(filled));
        });
        return Some(PendingApproval {
            request_id,
            tool_use_id,
            input,
            is_question: true,
            gone,
            answer: rx,
        });
    }

    let built = step_from_claude(tool_name, &input, folder);
    let gone_worker = Arc::clone(&gone);
    std::thread::spawn(move || {
        let (allow, by_hand) = host.approve(&built, gone_worker);
        let _ = tx.send(ApprovalReply::Step { allow, by_hand });
    });
    Some(PendingApproval {
        request_id,
        tool_use_id,
        input,
        is_question: false,
        gone,
        answer: rx,
    })
}

fn claude_question_form(key: &str, input: &Value) -> Form {
    let mut fields = Vec::new();
    if let Some(questions) = input.get("questions").and_then(Value::as_array) {
        for q in questions {
            let prompt = q
                .get("question")
                .and_then(Value::as_str)
                .unwrap_or("Question")
                .to_string();
            let header = q
                .get("header")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_string);
            let mut options: Vec<(String, String)> = Vec::new();
            let mut descriptions: Vec<Option<String>> = Vec::new();
            if let Some(arr) = q.get("options").and_then(Value::as_array) {
                for opt in arr {
                    let Some(label) = opt.get("label").and_then(Value::as_str) else {
                        continue;
                    };
                    options.push((label.to_string(), label.to_string()));
                    let desc = opt
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    descriptions.push(desc);
                }
            }
            let multi = q.get("multiSelect").and_then(Value::as_bool).unwrap_or(false);
            let mut field = Field::default();
            // Claude Code expects `answers` keyed by the full text of the question.
            field.name = prompt.clone();
            field.header = header;
            field.label = prompt;
            field.kind = if multi {
                "checkbox"
            } else if !options.is_empty() {
                "radio"
            } else {
                "text"
            };
            field.required = true;
            field.options = options;
            field.option_descriptions = descriptions;
            field.allow_other = true;
            fields.push(field);
        }
    }
    Form {
        key: key.to_string(),
        message: String::new(),
        fields,
    }
}

/// Claude Code expects `answers` values to be strings, with multi-select labels joined by `", "`.
fn format_claude_answers(answers: Map<String, Value>) -> Map<String, Value> {
    answers
        .into_iter()
        .filter_map(|(k, v)| {
            let text = match v {
                Value::String(s) => s,
                Value::Array(arr) => arr
                    .into_iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
                    .join(", "),
                Value::Null => return None,
                other => other.to_string(),
            };
            Some((k, Value::String(text)))
        })
        .collect()
}

fn send_control_deny(out: &mut impl Write, request_id: &str, message: &str) -> Result<(), String> {
    write_json(
        out,
        &json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": { "behavior": "deny", "message": message }
            }
        }),
    )
}

fn write_json(out: &mut impl Write, value: &Value) -> Result<(), String> {
    writeln!(out, "{value}")
        .and_then(|()| out.flush())
        .map_err(|e| e.to_string())
}

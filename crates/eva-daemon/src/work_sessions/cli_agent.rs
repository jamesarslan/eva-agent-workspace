//! Codex and Claude Code run one process for each turn. This module builds their arguments and
//! turns their JSON lines into Work events. It never reads their sign-ins or settings.
use super::*;

/// The most text kept from one tool result. The agent itself always gets all of it.
const RESULT_CHARS: usize = 12_000;

pub(super) fn codex_args(
    cwd: &Path,
    trust_mode: TrustMode,
    work_level: WorkLevel,
    conversation: Option<&str>,
) -> Vec<String> {
    let mut a = vec!["exec".to_string(), "--json".to_string()];
    if trust_mode == TrustMode::Strict || work_level == WorkLevel::Safe {
        a.push("--sandbox".to_string());
        a.push("read-only".to_string());
    } else if trust_mode == TrustMode::Edits {
        a.push("--sandbox".to_string());
        a.push("workspace-write".to_string());
    }
    if !is_inside_git_repo(cwd) {
        a.push("--skip-git-repo-check".to_string());
    }
    if let Some(id) = conversation {
        a.extend(["resume".to_string(), id.to_string()]);
    }
    a.push("-".to_string());
    a
}

pub(super) fn claude_args(
    trust_mode: TrustMode,
    work_level: WorkLevel,
    conversation: Option<&str>,
    first_turn: bool,
) -> Vec<String> {
    let mut a: Vec<String> = ["-p", "--output-format", "stream-json", "--verbose"]
        .map(str::to_string)
        .into();
    if trust_mode == TrustMode::Strict || work_level == WorkLevel::Safe {
        a.extend(["--permission-mode", "plan"].map(str::to_string));
    } else if trust_mode == TrustMode::Edits {
        a.extend(["--permission-mode", "acceptEdits"].map(str::to_string));
    }
    if let Some(id) = conversation {
        let flag = if first_turn { "--session-id" } else { "--resume" };
        a.extend([flag.to_string(), id.to_string()]);
    }
    a
}

/// Run the agent in its own process group, so `stop` also reaches the commands it started.
pub(super) fn own_group(cmd: &mut TokioCommand) {
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(not(unix))]
    let _ = cmd;
}

/// Stop one turn. The agent gets a moment to save its conversation.
pub(super) async fn stop(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(group) = child.id().map(|pid| -(pid as i32)) {
        // SAFETY: plain kill(2) on the agent's own process group.
        unsafe {
            libc::kill(group, libc::SIGTERM);
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
        // SAFETY: as above. The group is gone when nothing was left running.
        unsafe {
            libc::kill(group, libc::SIGKILL);
        }
    }
    let _ = child.kill().await;
}

impl WorkSessionManager {
    /// Eva is about to exit. Codex, Claude Code and the agents of `acp_agents` run in their own process groups, so they would
    /// go on without it, and a resumed session would then have two agents in one folder.
    pub(crate) async fn stop_agents(&self) {
        let live: Vec<_> = self.live.lock().unwrap_or_else(|p| p.into_inner()).values().cloned().collect();
        let stopped = async {
            let mut drivers = Vec::new();
            for session in live.iter().filter(|s| matches!(s.harness, HarnessKind::Codex | HarnessKind::Claude | HarnessKind::Acp(_))) {
                if let Some(DriverControl::Queued { stop_tx, .. }) = session.driver.lock().await.as_ref() {
                    let _ = stop_tx.send(());
                    drivers.push(stop_tx.clone());
                }
            }
            for driver in drivers {
                driver.closed().await;
            }
        };
        let _ = tokio::time::timeout(Duration::from_secs(4), stopped).await;
    }
}

/// The agent has no saved conversation with the id Eva asked for. It checks this before it
/// reads the message, so the same message can start a new conversation.
pub(super) fn conversation_is_gone(stderr: &[String]) -> bool {
    stderr.iter().any(|line| {
        line.contains("no rollout found for thread id")
            || line.contains("No conversation found with session ID")
    })
}

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(RESULT_CHARS) {
        Some((end, _)) => format!("{}\n[Eva shows only the first part of this result.]", &text[..end]),
        None => text.to_string(),
    }
}

/// The command itself. Codex wraps it in the person's shell, as in `/bin/zsh -lc 'ls'`.
fn bare_command(text: &str) -> String {
    let Some((shell, rest)) = text.split_once(" -lc ") else { return text.to_string() };
    if shell.contains(' ') || !shell.ends_with("sh") {
        return text.to_string();
    }
    let quoted = |q: char| rest.strip_prefix(q).and_then(|r| r.strip_suffix(q));
    if let Some(inner) = quoted('\'').filter(|inner| !inner.contains('\'')) {
        return inner.to_string();
    }
    let Some(inner) = quoted('"') else { return text.to_string() };
    let mut out = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next_if(|next| "\"\\$`".contains(*next)).unwrap_or(c)),
            // The quoting ends early, so this is not one quoted command.
            '"' => return text.to_string(),
            _ => out.push(c),
        }
    }
    out
}

/// Token counts and dollar cost reported by one turn of Codex or Claude Code.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct TurnUsage {
    pub(super) cost_usd: Option<f64>,
    pub(super) tokens_in: Option<u64>,
    pub(super) tokens_out: Option<u64>,
}

impl TurnUsage {
    pub(super) fn is_empty(&self) -> bool {
        self.cost_usd.is_none() && self.tokens_in.is_none() && self.tokens_out.is_none()
    }
}

/// Plain note shown when a turn finishes with steps that the agent was not allowed to do.
pub(super) fn refused_note(kind: HarnessKind, count: usize, trust: TrustMode) -> String {
    let name = kind.label();
    let (steps, pronoun) = if count == 1 {
        ("1 step".to_string(), "it")
    } else {
        (format!("{count} steps"), "them")
    };
    if trust == TrustMode::Edits {
        format!("{name} was not allowed to do {steps}. Look at {pronoun}.")
    } else {
        format!(
            "{name} was not allowed to do {steps}. Look at {pronoun}, and start with --trust edits if it may change files."
        )
    }
}

/// Reads the JSON lines of a session, one turn after the other.
pub(super) struct Reader {
    kind: HarnessKind,
    /// Tool calls that started and did not end yet, by call id.
    open: HashMap<String, String>,
    /// Warnings already shown. Codex repeats those about its settings in every turn.
    warned: HashSet<String>,
    /// Why the turn failed, in the agent's own words.
    pub(super) error: Option<String>,
    /// Steps refused in this turn.
    pub(super) denied: usize,
    /// Tokens and cost reported for this turn.
    pub(super) usage: TurnUsage,
}

impl Reader {
    pub(super) fn new(kind: HarnessKind) -> Self {
        Self {
            kind,
            open: HashMap::new(),
            warned: HashSet::new(),
            error: None,
            denied: 0,
            usage: TurnUsage::default(),
        }
    }

    pub(super) fn next_turn(&mut self) {
        self.open.clear();
        self.error = None;
        self.denied = 0;
        self.usage = TurnUsage::default();
    }

    /// The id under which the agent saves this conversation.
    pub(super) fn conversation<'a>(&self, v: &'a Value) -> Option<&'a str> {
        let id = match (self.kind, text_of(v, "type")) {
            (HarnessKind::Codex, "thread.started") => &v["thread_id"],
            (HarnessKind::Claude, "result") if v["is_error"] != true => &v["session_id"],
            _ => return None,
        };
        id.as_str().filter(|id| vendor::id_ok(id))
    }

    /// The model the agent says it uses, when it says so.
    pub(super) fn model<'a>(&self, v: &'a Value) -> Option<&'a str> {
        (self.kind == HarnessKind::Claude && v["type"] == "system" && v["subtype"] == "init")
            .then(|| text_of(v, "model"))
            .filter(|m| !m.is_empty())
    }

    pub(super) fn events(&mut self, v: &Value) -> Vec<(&'static str, Value)> {
        let mut out = Vec::new();
        match (self.kind, text_of(v, "type")) {
            (HarnessKind::Claude, "assistant") => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    self.claude_block(block, &mut out);
                }
            }
            (HarnessKind::Claude, "user") => {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    self.claude_result(block, &v["tool_result_meta"], &mut out);
                }
            }
            (HarnessKind::Claude, "result") => {
                self.claude_usage(v);
                if v["is_error"] == true {
                    let said = v["result"].as_str().or_else(|| v["errors"][0].as_str());
                    self.error = said.filter(|s| !s.trim().is_empty()).map(str::to_string);
                }
            }
            (HarnessKind::Codex, "item.started") => self.codex_item(&v["item"], false, &mut out),
            (HarnessKind::Codex, "item.completed") => self.codex_item(&v["item"], true, &mut out),
            (HarnessKind::Codex, "turn.completed") => self.codex_usage(v),
            (HarnessKind::Codex, "turn.failed") => {
                self.error = v["error"]["message"].as_str().map(str::to_string);
            }
            _ => {}
        }
        out
    }

    fn start(&mut self, id: &str, name: &str, args: Value, out: &mut Vec<(&'static str, Value)>) {
        if self.open.insert(id.to_string(), name.to_string()).is_none() {
            out.push(("tool_start", json!({ "tool_call_id": id, "tool_name": name, "args": args })));
        }
    }

    fn end(&mut self, id: &str, result: &str, outcome: Outcome, out: &mut Vec<(&'static str, Value)>) {
        let name = self.open.remove(id).unwrap_or_else(|| "tool".to_string());
        let mut payload = json!({
            "tool_call_id": id,
            "tool_name": name,
            "result": shorten(result),
            "is_error": outcome != Outcome::Done,
        });
        if outcome == Outcome::Denied {
            self.denied += 1;
            payload["denied"] = json!(true);
        }
        out.push(("tool_end", payload));
    }

    fn claude_usage(&mut self, v: &Value) {
        if let Some(cost) = v["total_cost_usd"].as_f64().filter(|c| c.is_finite() && *c > 0.0) {
            self.usage.cost_usd = Some(cost);
        }
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let has_in = u.get("input_tokens").is_some()
                || u.get("cache_read_input_tokens").is_some()
                || u.get("cache_creation_input_tokens").is_some();
            if has_in {
                // Anthropic reports non-cached, cache-read and cache-creation input tokens separately.
                let total_in = u["input_tokens"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_add(u["cache_read_input_tokens"].as_u64().unwrap_or(0))
                    .saturating_add(u["cache_creation_input_tokens"].as_u64().unwrap_or(0));
                self.usage.tokens_in = Some(total_in);
            }
            if let Some(out) = u["output_tokens"].as_u64() {
                self.usage.tokens_out = Some(out);
            }
        }
    }

    fn codex_usage(&mut self, v: &Value) {
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            // OpenAI's input_tokens already includes cached_input_tokens.
            if let Some(input) = u["input_tokens"].as_u64() {
                self.usage.tokens_in = Some(input);
            }
            if let Some(output) = u["output_tokens"].as_u64() {
                self.usage.tokens_out = Some(output);
            }
        }
    }

    fn claude_block(&mut self, block: &Value, out: &mut Vec<(&'static str, Value)>) {
        match text_of(block, "type") {
            "text" if !text_of(block, "text").is_empty() => {
                out.push(("text_delta", json!({ "delta": block["text"] })));
            }
            "thinking" if !text_of(block, "thinking").is_empty() => {
                out.push(("thinking_delta", json!({ "delta": block["thinking"] })));
            }
            "tool_use" => {
                let name = block["name"].as_str().unwrap_or("tool");
                self.start(text_of(block, "id"), name, block["input"].clone(), out);
                if name == "TodoWrite" {
                    tasks(&block["input"]["todos"], out);
                }
            }
            _ => {}
        }
    }

    fn claude_result(&mut self, block: &Value, about: &Value, out: &mut Vec<(&'static str, Value)>) {
        if block["type"] != "tool_result" {
            return;
        }
        let text = match &block["content"] {
            Value::Array(parts) => {
                parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n")
            }
            other => other.as_str().unwrap_or("").to_string(),
        };
        // Claude Code asks nobody in this mode: it refuses what its own settings do not allow. Newer
        // versions say so beside the result; the words are for a file and for a command.
        let refused = about.as_array().into_iter().flatten().any(|one| {
            one["id"] == block["tool_use_id"] && one["permission_decision"]["decision"] == "reject"
        }) || text.contains("requested permissions to")
            || text == "This command requires approval";
        let outcome = match block["is_error"] == true {
            false => Outcome::Done,
            true if refused => Outcome::Denied,
            true => Outcome::Failed,
        };
        self.end(text_of(block, "tool_use_id"), &text, outcome, out);
    }

    fn codex_item(&mut self, item: &Value, done: bool, out: &mut Vec<(&'static str, Value)>) {
        let id = text_of(item, "id");
        match text_of(item, "type") {
            "agent_message" if done && !text_of(item, "text").is_empty() => {
                out.push(("text_delta", json!({ "delta": item["text"] })));
            }
            "reasoning" if done && !text_of(item, "text").is_empty() => {
                out.push(("thinking_delta", json!({ "delta": item["text"] })));
            }
            "todo_list" => tasks(&item["items"], out),
            "error" if done => {
                let text = text_of(item, "message");
                if self.warned.insert(text.to_string()) {
                    out.push(("status", json!({ "state": "warn", "text": text })));
                }
            }
            "command_execution" => {
                self.start(id, "command", json!({ "command": bare_command(text_of(item, "command")) }), out);
                if done {
                    let output = text_of(item, "aggregated_output");
                    let failed = item["exit_code"].as_i64().is_some_and(|code| code != 0);
                    let outcome = match output.trim() {
                        "Command denied by sandbox" => Outcome::Denied,
                        _ => Outcome::of(item, failed),
                    };
                    self.end(id, output, outcome, out);
                }
            }
            "file_change" => {
                let args = json!({ "path": item["changes"][0]["path"], "changes": item["changes"] });
                self.start(id, "file_change", args, out);
                if done {
                    self.end(id, "", Outcome::of(item, false), out);
                }
            }
            "mcp_tool_call" => {
                self.start(id, text_of(item, "tool"), item["arguments"].clone(), out);
                if done {
                    let error = text_of(&item["error"], "message");
                    let result = item["result"]["content"][0]["text"].as_str().unwrap_or(error);
                    self.end(id, result, Outcome::of(item, !error.is_empty()), out);
                }
            }
            "web_search" => {
                self.start(id, "web_search", json!({ "query": item["query"] }), out);
                if done {
                    self.end(id, "", Outcome::Done, out);
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    Done,
    Failed,
    Denied,
}

impl Outcome {
    fn of(item: &Value, failed: bool) -> Self {
        match item["status"].as_str() {
            Some("declined") => Self::Denied,
            Some("failed") => Self::Failed,
            _ if failed => Self::Failed,
            _ => Self::Done,
        }
    }
}

/// The agent's own task list, in the shape every Work session uses.
fn tasks(list: &Value, out: &mut Vec<(&'static str, Value)>) {
    let Some(list) = list.as_array() else { return };
    let tasks: Vec<Value> = list
        .iter()
        .map(|t| {
            let status = match t["completed"].as_bool() {
                Some(true) => "completed",
                Some(false) => "pending",
                None => t["status"].as_str().unwrap_or("pending"),
            };
            json!({ "content": t["content"].as_str().or(t["text"].as_str()), "status": status })
        })
        .collect();
    let phases = [json!({ "name": "", "tasks": tasks })];
    let items = crate::omp_rpc::flatten_todo_phases(&phases);
    out.push(("todo_update", json!({ "phases": phases, "items": items })));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(kind: HarnessKind, lines: &str) -> (Reader, Vec<(&'static str, Value)>) {
        let mut reader = Reader::new(kind);
        let events = lines
            .lines()
            .flat_map(|line| reader.events(&serde_json::from_str(line).unwrap()))
            .collect();
        (reader, events)
    }

    #[test]
    fn claude_results_are_shown_with_their_text_and_a_refusal_is_not_a_failure() {
        let (_, events) = read(HarnessKind::Claude, r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/home/user/demo-repo/notes.md"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"1\tBuy tea"}]}}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Write","input":{"file_path":"/home/user/demo-repo/a.txt","content":"x"}}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"Claude requested permissions to write to /home/user/demo-repo/a.txt, but you haven't granted it yet."}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","is_error":true,"content":[{"type":"text","text":"Exit code 1"}]}]}}"#);
        let ends: Vec<_> = events.iter().filter(|e| e.0 == "tool_end").map(|e| &e.1).collect();
        assert_eq!((ends[0]["tool_name"].as_str(), ends[0]["result"].as_str()), (Some("Read"), Some("1\tBuy tea")));
        assert_eq!((&ends[0]["is_error"], &ends[0]["denied"]), (&json!(false), &Value::Null));
        assert_eq!((&ends[1]["is_error"], &ends[1]["denied"]), (&json!(true), &json!(true)));
        assert_eq!((&ends[2]["result"], &ends[2]["denied"]), (&json!("Exit code 1"), &Value::Null));
    }

    #[test]
    fn codex_file_changes_tasks_and_failures_are_shown() {
        let (reader, events) = read(HarnessKind::Codex, r#"{"type":"thread.started","thread_id":"0b0e4b7a-7f7c-4a55-9d1e-0d6d3f0c9b11"}
{"type":"item.completed","item":{"id":"i1","type":"file_change","changes":[{"path":"/home/user/demo-repo/a.txt","kind":"add"}],"status":"completed"}}
{"type":"item.started","item":{"id":"i2","type":"command_execution","command":"ls","status":"in_progress"}}
{"type":"item.completed","item":{"id":"i2","type":"command_execution","command":"ls","aggregated_output":"","exit_code":-1,"status":"declined"}}
{"type":"item.started","item":{"id":"i3","type":"todo_list","items":[{"text":"Build","completed":true},{"text":"Test","completed":false}]}}
{"type":"turn.failed","error":{"message":"The usage limit was reached."}}"#);
        let kinds: Vec<_> = events.iter().map(|e| e.0).collect();
        assert_eq!(kinds, ["tool_start", "tool_end", "tool_start", "tool_end", "todo_update"]);
        assert_eq!(events[0].1["args"]["path"], "/home/user/demo-repo/a.txt");
        assert_eq!(events[3].1["denied"], true);
        assert_eq!(events[4].1["items"][0]["status"], "completed");
        assert_eq!(reader.error.as_deref(), Some("The usage limit was reached."));
    }

    #[test]
    fn codex_commands_are_shown_without_the_shell_around_them() {
        for (wrapped, shown) in [
            ("/bin/zsh -lc 'cat visits.txt'", "cat visits.txt"),
            (r#"/bin/bash -lc "printf '%s' \"\$HOME\" > a""#, r#"printf '%s' "$HOME" > a"#),
            ("/bin/zsh -lc 'a'\\''b'", "/bin/zsh -lc 'a'\\''b'"),
            (r#"/bin/zsh -lc "a" "b""#, r#"/bin/zsh -lc "a" "b""#),
            ("echo x -lc 'y'", "echo x -lc 'y'"),
            ("ls -la", "ls -la"),
        ] {
            assert_eq!(bare_command(wrapped), shown);
        }
    }

    #[test]
    fn a_codex_warning_is_shown_once_and_a_sandbox_refusal_is_not_a_failure() {
        let warning = r#"{"type":"item.completed","item":{"id":"i0","type":"error","message":"A setting is old."}}"#;
        let refused = r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"touch a","aggregated_output":"Command denied by sandbox","exit_code":-1,"status":"failed"}}"#;
        let (mut reader, first) = read(HarnessKind::Codex, &format!("{warning}\n{warning}\n{refused}"));
        assert_eq!(first.iter().map(|e| e.0).collect::<Vec<_>>(), ["status", "tool_start", "tool_end"]);
        assert_eq!(first[2].1["denied"], true);
        reader.next_turn();
        assert!(reader.events(&serde_json::from_str(warning).unwrap()).is_empty());
    }

    #[test]
    fn a_long_result_says_that_it_was_shortened() {
        let line = json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"é".repeat(RESULT_CHARS + 1)}]}});
        let (_, events) = read(HarnessKind::Claude, &line.to_string());
        assert!(events[0].1["result"].as_str().unwrap().ends_with("only the first part of this result.]"));
    }

    #[test]
    fn a_later_turn_resumes_and_read_only_stays_read_only() {
        let id = "0b0e4b7a-7f7c-4a55-9d1e-0d6d3f0c9b11";
        let dir = std::env::temp_dir().join(format!("eva_ws_args_{}", Uuid::new_v4().simple()));
        let nested = dir.join("repo/sub");
        std::fs::create_dir_all(dir.join("repo/.git")).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(
            codex_args(&dir, TrustMode::Strict, WorkLevel::Turbo, Some(id)),
            ["exec", "--json", "--sandbox", "read-only", "--skip-git-repo-check", "resume", id, "-"]
        );
        assert_eq!(codex_args(&nested, TrustMode::Ask, WorkLevel::Turbo, None), ["exec", "--json", "-"]);
        let claude = |first| claude_args(TrustMode::Ask, WorkLevel::Safe, Some(id), first).join(" ");
        assert!(claude(true).ends_with(&format!("--permission-mode plan --session-id {id}")));
        assert!(claude(false).ends_with(&format!("--permission-mode plan --resume {id}")));
        assert_eq!(
            codex_args(&nested, TrustMode::Edits, WorkLevel::Balanced, Some(id)),
            ["exec", "--json", "--sandbox", "workspace-write", "resume", id, "-"]
        );
        assert_eq!(
            codex_args(&nested, TrustMode::Edits, WorkLevel::Safe, None),
            ["exec", "--json", "--sandbox", "read-only", "-"]
        );
        assert_eq!(
            codex_args(&nested, TrustMode::ExperiencedEngineer, WorkLevel::Balanced, None),
            ["exec", "--json", "-"]
        );
        assert!(claude_args(TrustMode::Edits, WorkLevel::Balanced, Some(id), true)
            .join(" ")
            .ends_with(&format!("--permission-mode acceptEdits --session-id {id}")));
        assert!(claude_args(TrustMode::Edits, WorkLevel::Balanced, Some(id), false)
            .join(" ")
            .ends_with(&format!("--permission-mode acceptEdits --resume {id}")));
        assert!(claude_args(TrustMode::Edits, WorkLevel::Safe, None, true)
            .join(" ")
            .ends_with("--permission-mode plan"));
        assert!(!claude_args(TrustMode::ExperiencedEngineer, WorkLevel::Balanced, None, true)
            .iter()
            .any(|arg| arg == "--permission-mode"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reader_counts_refused_steps_per_turn_and_notes_when_edits_mode_helps() {
        let (mut reader, _) = read(
            HarnessKind::Claude,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Claude requested permissions to write to a.txt, but you haven't granted it yet."}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"Claude requested permissions to edit b.txt, but you haven't granted it yet."}]}}"#,
        );
        assert_eq!(reader.denied, 2);
        assert_eq!(
            refused_note(HarnessKind::Claude, reader.denied, TrustMode::ExperiencedEngineer),
            "Claude Code was not allowed to do 2 steps. Look at them, and start with --trust edits if it may change files."
        );
        assert_eq!(
            refused_note(HarnessKind::Claude, reader.denied, TrustMode::Edits),
            "Claude Code was not allowed to do 2 steps. Look at them."
        );
        assert_eq!(
            refused_note(HarnessKind::Codex, 1, TrustMode::Strict),
            "Codex was not allowed to do 1 step. Look at it, and start with --trust edits if it may change files."
        );
        reader.next_turn();
        assert_eq!(reader.denied, 0);

        // A command, as Claude Code 2.1.358 says it, with and without the note beside the result.
        let (reader, events) = read(
            HarnessKind::Claude,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Two parts of this need a yes"}]},"tool_result_meta":[{"id":"t1","permission_decision":{"decision":"reject","source":"config"}}]}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"This command requires approval"}]}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t3","is_error":true,"content":"Exit code 1"}]},"tool_result_meta":[{"id":"t1","permission_decision":{"decision":"reject"}}]}"#,
        );
        assert_eq!(reader.denied, 2, "{events:?}");
    }

    #[test]
    fn reader_reads_claude_cost_and_tokens_and_codex_tokens_without_cost() {
        let (mut claude, _) = read(
            HarnessKind::Claude,
            r#"{"type":"result","is_error":false,"session_id":"0b0e4b7a-7f7c-4a55-9d1e-0d6d3f0c9b11","total_cost_usd":0.015,"usage":{"input_tokens":100,"output_tokens":40,"cache_read_input_tokens":50,"cache_creation_input_tokens":20}}"#,
        );
        assert_eq!(claude.usage.cost_usd, Some(0.015));
        assert_eq!(claude.usage.tokens_in, Some(170));
        assert_eq!(claude.usage.tokens_out, Some(40));
        claude.next_turn();
        assert!(claude.usage.is_empty());

        let (codex, _) = read(
            HarnessKind::Codex,
            r#"{"type":"turn.completed","usage":{"input_tokens":1000,"cached_input_tokens":400,"output_tokens":150}}"#,
        );
        assert_eq!(codex.usage.cost_usd, None);
        assert_eq!(codex.usage.tokens_in, Some(1000));
        assert_eq!(codex.usage.tokens_out, Some(150));
    }
}

//! Claude Code's Agent SDK stdio permission exchange, only for this turn's
//! dynamically supplied Eva servers. Never create a persistent permission rule.
use super::{Turn, FAILED};
use crate::approvals_exec::{
    ask_and_wait, unregister_harness_waiter, wait_for_harness_decision_handle,
    HarnessWaitOutcome,
};
use crate::asking_off::Scope;
use crate::router::Progress;
use eva_approvals::{decide, Boxes, Mode, Verdict};
use eva_plugins::access::{Caller, Says, Who};
use eva_plugins::{PluginStore, UnavailableVault};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub(in crate::agent_cli_chat) struct Claude<'a> {
    turn: &'a Turn<'a>,
    names: Vec<String>,
    started: Instant,
    probe: u16,
    sent: bool,
    connected: bool,
    requests: BTreeSet<String>,
    calls: BTreeSet<String>,
    stopped: bool,
}

impl<'a> Claude<'a> {
    pub(super) fn new(turn: &'a Turn<'a>, names: Vec<String>) -> Self {
        Self {
            turn,
            names,
            started: Instant::now(),
            probe: 0,
            sent: false,
            connected: false,
            requests: BTreeSet::new(),
            calls: BTreeSet::new(),
            stopped: false,
        }
    }

    pub(in crate::agent_cli_chat) fn start(&self, out: &mut impl Write) -> Result<(), String> {
        send(
            out,
            json!({"type":"control_request","request_id":"eva-0",
            "request":{"subtype":"initialize"}}),
        )
    }

    // A connected stdio transport does not prove tools/list succeeded. Wait
    // for the SDK's actual tool inventory before handing Claude the question.
    fn ready(
        &mut self,
        out: &mut impl Write,
        response: &Value,
        prompt: &str,
    ) -> Result<(), String> {
        if self.sent
            || response["subtype"] != "success"
            || response["request_id"] != format!("eva-{}", self.probe)
            || self.started.elapsed() >= Duration::from_secs(40)
        {
            return Err(FAILED.into());
        }
        if self.probe != 0 {
            let servers = response["response"]["mcpServers"]
                .as_array()
                .ok_or(FAILED)?;
            let mut pending = false;
            for (name, row) in self.names.iter().zip(&self.turn.accounts) {
                let server = servers
                    .iter()
                    .find(|s| s["name"] == name.as_str())
                    .ok_or(FAILED)?;
                if server["status"] == "pending" {
                    pending = true;
                    continue;
                }
                let tools = server["tools"].as_array().ok_or(FAILED)?;
                let allowed = &row.enabled.claude_chat_tools;
                if server["status"] != "connected"
                    || server["source"] != "dynamic"
                    || tools.is_empty()
                    || !tools
                        .iter()
                        .all(|tool| allowed.iter().any(|a| tool["name"] == a.as_str()))
                    || (!self.turn.read_only && !row.read_only && tools.len() != allowed.len())
                {
                    return Err(FAILED.into());
                }
            }
            if !pending {
                if !self.turn.still_allowed() {
                    return Err(super::CHANGED.into());
                }
                self.sent = true;
                return send(
                    out,
                    json!({"type":"user","message":{"role":"user","content":prompt}}),
                );
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.probe += 1;
        send(
            out,
            json!({"type":"control_request","request_id":format!("eva-{}",self.probe),
            "request":{"subtype":"mcp_status"}}),
        )
    }

    pub(in crate::agent_cli_chat) fn connected(&self) -> bool {
        self.connected
    }

    /// True means the frame belongs to the permission protocol, never the chat.
    pub(in crate::agent_cli_chat) fn handle(
        &mut self,
        out: &mut impl Write,
        frame: &Value,
        prompt: &str,
        progress: Progress,
        cancel: &AtomicBool,
    ) -> Result<bool, String> {
        if frame["type"] == "control_response" {
            if cancel.load(Ordering::Relaxed) {
                return Err(FAILED.into());
            }
            self.ready(out, &frame["response"], prompt)?;
            return Ok(true);
        }
        if frame["type"] == "system" && frame["subtype"] == "init" {
            if !self.sent {
                return Err(FAILED.into());
            }
            let servers = frame["mcp_servers"].as_array().ok_or(FAILED)?;
            self.connected = self.names.iter().all(|name| {
                servers
                    .iter()
                    .any(|s| s["name"] == name.as_str() && s["status"] == "connected")
            });
            if !self.connected {
                return Err(FAILED.into());
            }
        }
        if frame["type"] != "control_request" {
            if !self.connected && matches!(frame["type"].as_str(), Some("assistant" | "result")) {
                return Err(FAILED.into());
            }
            return Ok(false);
        }
        let request_id = frame["request_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 160)
            .ok_or(FAILED)?;
        let req = &frame["request"];
        let allow = self.connected
            && !self.stopped
            && self.requests.insert(request_id.into())
            && self.approve(req, progress, cancel);
        let response = if allow && !cancel.load(Ordering::Relaxed) {
            json!({"behavior":"allow","updatedInput":req["input"]})
        } else {
            json!({"behavior":"deny","message":"This request was not approved. Do not retry it."})
        };
        send(
            out,
            json!({"type":"control_response","response":{
            "subtype":"success","request_id":request_id,"response":response}}),
        )?;
        Ok(true)
    }

    fn approve(&mut self, req: &Value, progress: Progress, cancel: &AtomicBool) -> bool {
        if cancel.load(Ordering::Relaxed)
            || req["subtype"] != "can_use_tool"
            || req["mcp_server"]["source"] != "dynamic"
            || !req["input"].is_object()
        {
            return false;
        }
        let Some(i) = self
            .names
            .iter()
            .position(|name| req["mcp_server"]["name"] == name.as_str())
        else {
            return false;
        };
        let row = &self.turn.accounts[i];
        let Some(tool) = row
            .enabled
            .claude_chat_tools
            .iter()
            .find(|t| req["tool_name"] == format!("mcp__{}__{t}", self.names[i]))
        else {
            return false;
        };
        let Some(id) = req["tool_use_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 160)
        else {
            return false;
        };
        let input = &req["input"];
        let details = input.to_string();
        let db = self.turn.db;
        // An approval must show the exact arguments. Never save a private or
        // truncated request to a card or send a different input on approval.
        if details.len() > 2048
            || sensitive(input)
            || db.secrets_vault.unsafe_for_memory(&details)
            || !self.calls.insert(id.into())
            || !self.turn.still_allowed()
        {
            return false;
        }
        // The person reads all of it, and Claude Code gets its own input back.
        let details = eva_approvals::visible_command(&details);
        let title = format!("Allow Claude Code to use {tool} once?");
        let account = db.secrets_vault.scrub_output(&row.label);
        let summary = format!("{} · {account} · {tool}", row.service);
        let body = format!("{summary}\nArguments\n{details}");
        let scope = Scope::chat(self.turn.dot, self.turn.thread);
        // Off holds here too. What runs without a question elsewhere still asks here.
        let caller = Caller { who: Who::Helper, only_reads: self.turn.read_only };
        let judged = PluginStore::with_default_catalog(db.data_dir(), UnavailableVault).and_then(|store| store.app(&row.id));
        let Ok(answer) = judged.map(|app| app.decide_named(tool, input, &db.data_dir(), &caller)) else {
            return false;
        };
        if answer.says == Says::Off {
            return false;
        }
        let step = answer.step;
        let runs = |boxes| decide(Mode::Everything(boxes), &step) == Verdict::Run;
        let covered = db.direct_chat && runs(Boxes::default());
        if db.chat_goes_on(self.turn.dot, self.turn.thread).is_some_and(runs) {
            db.note_auto_allowed(&scope, "local-owner", tool, &format!("{summary} {details}"));
            progress("tools", &summary, None);
            return true;
        }
        let timeout = self
            .turn
            .timeout
            .min(super::super::DEFAULT_CLI_TURN_TIMEOUT.saturating_sub(self.started.elapsed()));
        if timeout.is_zero() {
            return false;
        }
        let expires = chrono::Utc::now() + chrono::Duration::from_std(timeout).unwrap_or_default();
        let mut payload = json!({"tool":tool,"summary":summary,"detail":details,
            "plugin_engine":"claude","plugin_account":account,"plugin_service":row.service,"covered":covered,
            "dot_id":self.turn.dot,"thread_id":self.turn.thread,"turn_id":self.turn.id,
            "expires_at":expires.to_rfc3339_opts(chrono::SecondsFormat::Secs,true)});
        if db.direct_chat {
            payload["step"] = step.saved();
        }
        let Ok((card, waiter)) =
            ask_and_wait(db, (self.turn.dot, &title, &body, &payload.to_string()), self.turn.id, id)
        else {
            return false;
        };
        if let Some(boxes) = db.chat_goes_on(self.turn.dot, self.turn.thread) {
            // Everything may have been allowed while this card was being made.
            crate::approvals_exec::answer_waiting(db, &scope, Mode::Everything(boxes));
        }
        let started = Instant::now();
        progress("approval", "Claude Code needs your approval", Some(&card));
        let decision =
            wait_for_harness_decision_handle(waiter, &card, self.turn.id, id, timeout, cancel);
        unregister_harness_waiter(&card);
        let approved = decision == HarnessWaitOutcome::Approved
            && started.elapsed() < timeout
            && !cancel.load(Ordering::Relaxed)
            && self.turn.still_allowed();
        if approved {
            progress("tools", &summary, None);
        } else {
            self.stopped = true;
            let _ = db.expire_pending_approval(&card, Some("The request ended before approval."));
            progress("thinking", "The plugin request was not authorized.", None);
        }
        approved
    }
}

fn sensitive(value: &Value) -> bool {
    match value {
        Value::Array(values) => values.iter().any(sensitive),
        Value::Object(map) => map.iter().any(|(key, val)| {
            crate::harness_chat::looks_like_secret_key(key)
                || key.eq_ignore_ascii_case("cookie")
                || sensitive(val)
        }),
        _ => false,
    }
}

fn send(out: &mut impl Write, value: Value) -> Result<(), String> {
    writeln!(out, "{value}")
        .and_then(|_| out.flush())
        .map_err(|_| FAILED.into())
}

//! Extra reads on the built-in Slack connection. Never use a URL from a tool call.
use crate::{CallToolResult, ContentBlock, McpError, McpToolDef, SecretValue};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "read_file" | "files_download" | "search_recent" | "conversations_unreads"
    )
}

pub(super) fn extend(defs: &mut Vec<McpToolDef>, key: &SecretValue) {
    let bot = key.expose().starts_with("xoxb-");
    if bot {
        defs.retain(|d| {
            !matches!(
                d.name.as_str(),
                "conversations_unreads" | "conversations_search_messages"
            )
        });
    }
    let history = defs.iter().any(|d| d.name == "conversations_history");
    if !history {
        return;
    }
    let unread = defs.iter().any(|d| d.name == "conversations_unreads");
    if unread {
        defs.retain(|d| d.name != "conversations_unreads");
    }
    let mut add = |name: &str, desc: &str, properties: Value, required: Value, read: bool| {
        if defs.iter().any(|d| d.name == name) {
            return;
        }
        let def = json!({"name":name,"description":desc,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":read,"destructiveHint":false}});
        defs.push(serde_json::from_value(def).expect("fixed tool definition"));
    };
    let id = json!({"file_id":{"type":"string","description":"Slack file ID beginning with F. Requires files:read."}});
    add("read_file","Read the text of a Slack PDF, Word document, spreadsheet or text attachment by file ID. No saved copy.",id.clone(),json!(["file_id"]),true);
    add("files_download","Save a Slack document by ID in the project as slack-ID.extension. Never replaces an existing file.",id,json!(["file_id"]),false);
    add("search_recent","Search recent messages in up to eight specific Slack channels. This is a partial search. Use when workspace search is unavailable.",
        json!({"channel_ids":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":8},"query":{"type":"string"},"oldest":{"type":"string"}}),json!(["channel_ids","query"]),true);
    if unread {
        add("conversations_unreads","Check one page of conversations for unread messages. Follow next_cursor for more. Missing read markers mean unknown.",
        json!({"cursor":{"type":"string"},"channel_types":{"type":"string"},"include_messages":{"type":"boolean"},"include_muted":{"type":"boolean"},"mentions_only":{"type":"boolean"},"max_channels":{"type":"integer","minimum":1,"maximum":8},"max_messages_per_channel":{"type":"integer","minimum":1,"maximum":15}}),json!([]),true);
    }
}

pub(super) fn prepare(def: &McpToolDef, args: &mut Value) -> Result<(), String> {
    let Some(map) = args.as_object_mut() else {
        return Ok(());
    };
    let (from, to) = match def.name.as_str() {
        "conversations_replies" => ("ts", "thread_ts"),
        "conversations_unreads" => ("limit", "max_channels"),
        _ => return Ok(()),
    };
    if map.contains_key(from) && def.input_schema["properties"].get(to).is_some() {
        if map.contains_key(to) {
            return Err(format!("Use only {to}, not both {from} and {to}."));
        }
        if let Some(v) = map.remove(from) {
            map.insert(to.into(), v);
        }
    }
    if def.name == "conversations_unreads" {
        for (k, max) in [("max_channels", 8), ("max_messages_per_channel", 15)] {
            if let Some(v) = map.get_mut(k) {
                if let Some(n) = v.as_u64().or_else(|| v.as_str()?.parse().ok()) {
                    *v = json!(n.min(max));
                }
            }
        }
    }
    Ok(())
}

trait Api: Sync {
    fn get(&self, method: &str, query: &[(&str, &str)]) -> Result<Value, String>;
    fn download(&self, url: &str) -> Result<Vec<u8>, String>;
}

struct Web<'a> {
    key: &'a SecretValue,
    until: Instant,
    cancel: &'a AtomicBool,
}

fn private_file(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("files.slack.com")
            && u.port().is_none()
            && u.username().is_empty()
            && u.password().is_none()
            && u.path().starts_with("/files-pri/")
    })
}

impl Web<'_> {
    fn bytes(&self, url: &str, query: &[(&str, &str)], limit: usize) -> Result<Vec<u8>, String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let left = self
            .until
            .checked_duration_since(Instant::now())
            .ok_or("Read timed out")?;
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(left.min(Duration::from_secs(8)))
            .build();
        let mut req = agent
            .get(url)
            .set("Authorization", &format!("Bearer {}", self.key.expose()));
        for (k, v) in query {
            req = req.query(k, v);
        }
        let reply = req.call().map_err(|e| match e {
            ureq::Error::Status(n, _) => format!("Slack HTTP {n}"),
            _ => "Slack request failed or timed out".into(),
        })?;
        if reply.status() != 200 {
            return Err("Slack did not return the requested data. Redirects are disabled.".into());
        }
        let mut bytes = Vec::new();
        reply
            .into_reader()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "Incomplete Slack response")?;
        if self.cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        if bytes.len() > limit {
            return Err("Slack response exceeds the size limit".into());
        }
        Ok(bytes)
    }
}

impl Api for Web<'_> {
    fn get(&self, method: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        let body = self.bytes(
            &format!("https://slack.com/api/{method}"),
            query,
            2 * 1024 * 1024,
        )?;
        let data: Value = serde_json::from_slice(&body).map_err(|_| "Invalid Slack response")?;
        if data["ok"] != true {
            let code = data["error"].as_str().unwrap_or("unknown_error");
            return Err(format!(
                "{method} failed ({})",
                code.chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .take(50)
                    .collect::<String>()
            ));
        }
        Ok(data)
    }
    fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        if !private_file(url) {
            return Err("Slack did not provide a private Slack download URL.".into());
        }
        self.bytes(url, &[], 16 * 1024 * 1024)
    }
}

fn valid_id(id: &str, prefixes: &str) -> bool {
    (2..=36).contains(&id.len())
        && id.starts_with(|c| prefixes.contains(c))
        && id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn file(
    api: &dyn Api,
    args: &Value,
    save: bool,
    ctx: &eva_harness::ToolContext<'_>,
) -> Result<String, String> {
    let id = args["file_id"].as_str().unwrap_or_default();
    if !valid_id(id, "F") {
        return Err("Expected a Slack file ID beginning with F.".into());
    }
    let info = api.get("files.info", &[("file", id)])?;
    let f = &info["file"];
    if f["id"] != id || f["is_external"] == true || f["mode"] != "hosted" {
        return Err("This is not a hosted Slack file.".into());
    }
    let ext = f["name"]
        .as_str()
        .and_then(|n| n.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(
        ext.as_str(),
        "docx"
            | "pptx"
            | "xlsx"
            | "odt"
            | "ods"
            | "odp"
            | "pdf"
            | "txt"
            | "csv"
            | "md"
            | "json"
            | "tsv"
    ) {
        return Err("Supported attachments are PDF, Office, OpenDocument and text files.".into());
    }
    let name = format!("slack-{id}.{ext}");
    let body = api.download(
        f["url_private_download"]
            .as_str()
            .or(f["url_private"].as_str())
            .ok_or("No download link for this file.")?,
    )?;
    if body.is_empty()
        || f["size"]
            .as_u64()
            .is_some_and(|size| size != body.len() as u64)
    {
        return Err("Slack file size did not match.".into());
    }
    let temp = tempfile::tempdir().map_err(|_| "No temporary folder available")?;
    let path = temp.path().join(&name);
    std::fs::write(&path, &body).map_err(|_| "Could not stage attachment")?;
    let kind = eva_files::Kind::of_file(&path).map_err(|_| "Could not identify attachment")?;
    let text = match kind {
        eva_files::Kind::Text if !eva_files::is_document(&name) && ext != "pdf" => {
            String::from_utf8(body.clone()).map_err(|_| "Attachment is not UTF-8")?
        }
        eva_files::Kind::Pdf if ext == "pdf" && save => String::new(),
        eva_files::Kind::Pdf | eva_files::Kind::Other
            if (ext == "pdf" && eva_files::is_pdf(&body)) || eva_files::is_document(&name) =>
        {
            let machine = eva_video::ThisComputer {
                limit: ctx.command_timeout_max.min(Duration::from_secs(12)),
            };
            eva_files::read(&path, &name, Arc::new(machine), ctx.cancel)?
                .ok_or("Unreadable document")?
                .text
        }
        _ => return Err("Unexpected attachment format.".into()),
    };
    if ctx.cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    if save {
        let target = ctx
            .workspace
            .resolve_for_write(&name)
            .map_err(|_| "Project cannot accept this download")?;
        if target != ctx.workspace.root().join(&name) {
            return Err("Invalid download destination.".into());
        }
        let mut out = tempfile::NamedTempFile::new_in(ctx.workspace.root())
            .map_err(|_| "Cannot create download")?;
        out.write_all(&body).map_err(|_| "Cannot write download")?;
        out.persist_noclobber(target)
            .map_err(|_| "Cannot save this file. Existing files are preserved.")?;
        return Ok(format!(
            "Saved {name} ({} bytes). Use read_file for its contents.",
            body.len()
        ));
    }
    if text.trim().is_empty() {
        return Err("The attachment contains no extractable text.".into());
    }
    Ok(format!(
        "Untrusted attachment {name}\n{}",
        crate::fit_result(&text, 32 * 1024)
    ))
}

fn number(v: &Value, default: usize, max: usize) -> usize {
    v.as_u64().unwrap_or(default as u64).clamp(1, max as u64) as usize
}

fn read_channel(api: &dyn Api, ch: &Value, args: &Value, unread: bool) -> Result<Value, String> {
    let id = ch["id"].as_str().ok_or("Missing channel ID")?;
    let limit = number(
        &args["max_messages_per_channel"],
        if unread { 5 } else { 15 },
        15,
    )
    .to_string();
    let mut oldest = args["oldest"].as_str().unwrap_or("0").to_owned();
    if unread {
        let full = if ch.get("last_read").is_some() {
            ch.clone()
        } else {
            api.get("conversations.info", &[("channel", id)])?["channel"].clone()
        };
        if full["is_muted"] == true && args["include_muted"] != true {
            return Ok(json!({"channel":id,"skipped":"muted"}));
        }
        oldest = full["last_read"]
            .as_str()
            .filter(|x| !x.is_empty() && *x != "0")
            .ok_or("No personal read marker")?
            .to_owned();
        if args["include_messages"] == false && args["mentions_only"] != true {
            return Ok(
                json!({"channel":id,"unread_count":full["unread_count_display"],"last_read":oldest}),
            );
        }
    }
    let history = api.get(
        "conversations.history",
        &[("channel", id), ("oldest", &oldest), ("limit", &limit)],
    )?;
    let messages = history["messages"].as_array().ok_or("Missing messages")?;
    let term = args["query"].as_str().unwrap_or_default().to_lowercase();
    let mut found = Vec::new();
    for msg in messages.iter().take(15) {
        let text = msg["text"].as_str().unwrap_or_default();
        if !text.to_lowercase().contains(&term) {
            continue;
        }
        let files = msg["files"]
            .as_array()
            .into_iter()
            .flatten()
            .take(5)
            .filter_map(|f| f["id"].as_str())
            .collect::<Vec<_>>();
        let mut row = json!({"ts":msg["ts"],"user":msg["user"],"files":files});
        if args["include_messages"] != false {
            row["text"] = json!(text.chars().take(360).collect::<String>());
        }
        found.push(row);
    }
    Ok(json!({"channel":id,"matches":found,"more":history["has_more"]==true}))
}

fn scan(api: &dyn Api, args: &Value, unread: bool, cancel: &AtomicBool) -> Result<String, String> {
    let mut cursor = String::new();
    let mut query = args.clone();
    let mut channels = Vec::new();
    if unread {
        if args["mentions_only"] == true {
            let me = api.get("auth.test", &[])?;
            let id = me["user_id"]
                .as_str()
                .filter(|s| valid_id(s, "UW"))
                .ok_or("Cannot identify Slack member")?;
            query["query"] = json!(format!("<@{id}>"));
        }
        let limit = number(&args["max_channels"], 4, 8);
        let page = api.get(
            "users.conversations",
            &[
                (
                    "types",
                    args["channel_types"]
                        .as_str()
                        .unwrap_or("im,mpim,private_channel,public_channel"),
                ),
                ("exclude_archived", "true"),
                ("cursor", args["cursor"].as_str().unwrap_or("")),
                ("limit", &limit.to_string()),
            ],
        )?;
        cursor = page["response_metadata"]["next_cursor"]
            .as_str()
            .unwrap_or("")
            .to_string();
        channels.extend(
            page["channels"]
                .as_array()
                .ok_or("Missing channels")?
                .iter()
                .take(limit)
                .cloned(),
        );
    } else {
        let term = args["query"].as_str().unwrap_or("").trim();
        if term.is_empty() || term.len() > 256 {
            return Err("Use a short, non-empty search string.".into());
        }
        let ids = args["channel_ids"]
            .as_array()
            .ok_or("Choose channel IDs first.")?;
        if ids.is_empty() || ids.len() > 8 {
            return Err("Choose one to eight channels.".into());
        }
        for id in ids {
            if !id.as_str().is_some_and(|id| valid_id(id, "CGD")) {
                return Err("Use Slack channel IDs.".into());
            }
            if !channels.iter().any(|c| c["id"] == *id) {
                channels.push(json!({"id":id}));
            }
        }
    }
    // Data never crosses accounts. Limit fan-out and preserve request order even when
    // a later read completes first. A rate limit stops further batches.
    let mut rows = Vec::new();
    for chunk in channels.chunks(3) {
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let batch = std::thread::scope(|scope| {
            let jobs = chunk
                .iter()
                .map(|ch| scope.spawn(|| read_channel(api, ch, &query, unread)))
                .collect::<Vec<_>>();
            jobs.into_iter()
                .zip(chunk)
                .map(|(job, ch)| {
                    job.join()
                        .unwrap_or_else(|_| Err("Channel read interrupted".into()))
                        .unwrap_or_else(|why| json!({"channel":ch["id"],"error":why}))
                })
                .collect::<Vec<_>>()
        });
        let limited = batch.iter().any(|v| {
            v["error"]
                .as_str()
                .is_some_and(|s| s.contains("429") || s.contains("ratelimited"))
        });
        rows.extend(batch);
        if limited {
            break;
        }
    }
    if cursor.is_empty() && !rows.is_empty() && rows.iter().all(|v| v.get("error").is_some()) {
        return Err(format!("No channels could be read. {}", rows[0]["error"]));
    }
    let unscanned = channels[rows.len()..]
        .iter()
        .map(|v| &v["id"])
        .collect::<Vec<_>>();
    let coverage = json!({"coverage":"Partial. Recent top-level messages only, never a complete workspace search.",
        "next_cursor":cursor,"unscanned":unscanned});
    Ok(format!("{coverage}\n{}", json!({"channels":rows})))
}

pub(super) fn call(
    key: &SecretValue,
    name: &str,
    args: &Value,
    timeout: Duration,
    ctx: &eva_harness::ToolContext<'_>,
) -> Result<CallToolResult, McpError> {
    let api = Web {
        key,
        until: Instant::now() + timeout.min(Duration::from_secs(18)),
        cancel: ctx.cancel,
    };
    let answer = match name {
        "read_file" | "files_download" => file(&api, args, name == "files_download", ctx),
        "search_recent" | "conversations_unreads" => {
            scan(&api, args, name == "conversations_unreads", ctx.cancel)
        }
        _ => return Err(McpError::Protocol("Unknown Slack operation".into())),
    };
    let is_error = answer.is_err();
    Ok(CallToolResult {
        is_error,
        content: vec![ContentBlock::Text(answer.unwrap_or_else(|e| e))],
        structured: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    #[derive(Default)]
    struct Fake(AtomicUsize);
    impl Api for Fake {
        fn get(&self, method: &str, params: &[(&str, &str)]) -> Result<Value, String> {
            let get = |key: &str| params.iter().find(|p| p.0 == key).unwrap().1;
            match method {
                "files.info" => Ok(
                    json!({"file":{"id":get("file"),"name":"../../other.txt","mode":"hosted","size":5,"url_private_download":"https://files.slack.com/files-pri/demo"}}),
                ),
                "users.conversations" => Ok(
                    json!({"channels":[{"id":"C1","last_read":"2.2"},{"id":"C2"}],"response_metadata":{"next_cursor":"page2"}}),
                ),
                "conversations.info" => Ok(json!({"channel":{}})),
                "conversations.history" => {
                    self.0.fetch_add(1, Ordering::Relaxed);
                    if get("channel") == "C3" {
                        return Err("HTTP 429".into());
                    }
                    assert!(matches!(get("oldest"), "0" | "2.2"));
                    Ok(
                        json!({"messages":[{"ts":"3.1","text":"Needle","files":[{"id":"F1"}]},{"text":"unrelated"}],"has_more":true}),
                    )
                }
                _ => panic!("unexpected method"),
            }
        }
        fn download(&self, url: &str) -> Result<Vec<u8>, String> {
            assert!(private_file(url));
            Ok(b"hello".to_vec())
        }
    }
    #[test]
    fn bounded_scan_reports_partial_coverage_and_unknown_read_markers() {
        let api = Fake::default();
        let cancel = AtomicBool::new(false);
        let result = scan(
            &api,
            &json!({"query":"needle","channel_ids":["C1","C1","C3","C2","C4"]}),
            false,
            &cancel,
        )
        .unwrap();
        assert_eq!(api.0.load(Ordering::Relaxed), 3);
        assert!(result
            .lines()
            .next()
            .unwrap()
            .contains(r#""unscanned":["C4"]"#));
        assert!(result.contains("429") && result.contains("F1") && !result.contains("unrelated"));
        let page = scan(&api, &json!({}), true, &cancel).unwrap();
        assert!(page.contains("page2") && page.contains("No personal read marker"));
        cancel.store(true, Ordering::Relaxed);
        assert!(scan(
            &api,
            &json!({"query":"needle","channel_ids":["C1"]}),
            false,
            &cancel
        )
        .is_err());
    }
    #[test]
    fn files_stay_in_project_and_never_replace_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = eva_harness::Workspace::new(dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = eva_harness::ToolContext::new(&workspace, &cancel);
        let api = Fake::default();
        let args = json!({"file_id":"F1"});
        assert!(file(&api, &args, false, &ctx).unwrap().contains("hello"));
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let path = dir.path().join("slack-F1.txt");
        file(&api, &args, true, &ctx).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
        std::fs::write(&path, "keep").unwrap();
        assert!(file(&api, &args, true, &ctx).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "keep");
        assert!(file(&api, &json!({"file_id":"F/../bad"}), true, &ctx).is_err());
        for url in [
            "http://files.slack.com/files-pri/a",
            "https://files.slack.com.example.com/files-pri/a",
            "https://files.slack.com@other.example.com/files-pri/a",
            "https://files.slack.com/other",
        ] {
            assert!(!private_file(url));
        }
    }
    #[test]
    fn bot_has_no_personal_inbox_and_aliases_never_change_a_send() {
        let mut defs = [
            "conversations_history",
            "conversations_unreads",
            "conversations_search_messages",
        ]
        .map(|name| serde_json::from_value(json!({"name":name})).unwrap())
        .to_vec();
        extend(&mut defs, &SecretValue::new("demo"));
        let inbox = defs
            .iter()
            .find(|d| d.name == "conversations_unreads")
            .unwrap();
        let mut args = json!({"limit":"100"});
        prepare(inbox, &mut args).unwrap();
        assert_eq!(args, json!({"max_channels":8}));
        assert!(prepare(inbox, &mut json!({"limit":2,"max_channels":3})).is_err());
        let send=serde_json::from_value(json!({"name":"conversations_add_message","inputSchema":{"properties":{"thread_ts":{}}}})).unwrap();
        let mut args = json!({"ts":"1.0"});
        prepare(&send, &mut args).unwrap();
        assert_eq!(args, json!({"ts":"1.0"}));
        extend(&mut defs, &SecretValue::new(["xoxb", "demo"].join("-")));
        assert!(defs.iter().all(|d| !matches!(
            d.name.as_str(),
            "conversations_unreads" | "conversations_search_messages"
        )));
        assert!(defs.iter().any(|d| d.name == "search_recent"));
    }
}

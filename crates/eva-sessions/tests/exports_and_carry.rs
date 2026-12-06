#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use eva_harness::{Message, Session};
use eva_sessions::{
    carry_over, carry_over_id, list_chatgpt_export, list_chatgpt_json, list_claude_export,
    list_claude_json, read_chatgpt_export, read_chatgpt_json, read_claude_export,
    read_claude_json, CarryOverOptions, CarryOverSource, SessionError, SessionSummary, StoreKind,
    TurnSpeaker,
};
use serde_json::json;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "eva-sessions-exports-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut writer = ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, bytes) in entries {
        writer.start_file(*name, opts).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

fn chatgpt_fixture_bytes() -> Vec<u8> {
    let data = json!([
        {
            "id": "cgpt-conv-1",
            "title": "Sorting vectors in Rust",
            "create_time": 1730000000.0,
            "update_time": 1730000300.0,
            "current_node": "n-a2",
            "mapping": {
                "n-root": {
                    "id": "n-root",
                    "parent": null,
                    "children": ["n-sys"],
                    "message": null
                },
                "n-sys": {
                    "id": "n-sys",
                    "parent": "n-root",
                    "children": ["n-hidden"],
                    "message": {
                        "author": {"role": "system"},
                        "create_time": 1730000001.0,
                        "content": {"content_type": "text", "parts": ["Hidden system instructions"]}
                    }
                },
                "n-hidden": {
                    "id": "n-hidden",
                    "parent": "n-sys",
                    "children": ["n-u1"],
                    "message": {
                        "author": {"role": "user"},
                        "create_time": 1730000002.0,
                        "content": {"content_type": "text", "parts": ["Custom profile instructions"]},
                        "metadata": {"is_user_system_message": true}
                    }
                },
                "n-u1": {
                    "id": "n-u1",
                    "parent": "n-hidden",
                    "children": ["n-abandoned", "n-tool-call"],
                    "message": {
                        "author": {"role": "user"},
                        "create_time": 1730000010.0,
                        "content": {
                            "content_type": "text",
                            "parts": ["How do I sort a Vec<i32> in place?"]
                        },
                        "metadata": {
                            "attachments": [
                                {"id": "file-1", "name": "notes.md"}
                            ]
                        }
                    }
                },
                "n-abandoned": {
                    "id": "n-abandoned",
                    "parent": "n-u1",
                    "children": ["n-abandoned-u2"],
                    "message": {
                        "author": {"role": "assistant"},
                        "create_time": 1730000020.0,
                        "content": {"content_type": "text", "parts": ["Abandoned draft answer."]}
                    }
                },
                "n-abandoned-u2": {
                    "id": "n-abandoned-u2",
                    "parent": "n-abandoned",
                    "children": [],
                    "message": {
                        "author": {"role": "user"},
                        "create_time": 1730000030.0,
                        "content": {"content_type": "text", "parts": ["Abandoned follow-up."]}
                    }
                },
                "n-tool-call": {
                    "id": "n-tool-call",
                    "parent": "n-u1",
                    "children": ["n-tool-out"],
                    "message": {
                        "author": {"role": "assistant"},
                        "create_time": 1730000040.0,
                        "recipient": "python",
                        "content": {"content_type": "code", "text": "print(sorted([3, 1, 2]))"}
                    }
                },
                "n-tool-out": {
                    "id": "n-tool-out",
                    "parent": "n-tool-call",
                    "children": ["n-thoughts"],
                    "message": {
                        "author": {"role": "tool"},
                        "create_time": 1730000045.0,
                        "content": {"content_type": "execution_output", "text": "[1, 2, 3]"}
                    }
                },
                "n-thoughts": {
                    "id": "n-thoughts",
                    "parent": "n-tool-out",
                    "children": ["n-a1"],
                    "message": {
                        "author": {"role": "assistant"},
                        "create_time": 1730000050.0,
                        "content": {"content_type": "thoughts", "parts": ["Internal reasoning"]}
                    }
                },
                "n-a1": {
                    "id": "n-a1",
                    "parent": "n-thoughts",
                    "children": ["n-u2"],
                    "message": {
                        "author": {"role": "assistant"},
                        "create_time": 1730000060.0,
                        "recipient": "all",
                        "content": {
                            "content_type": "text",
                            "parts": ["Use `sort` on the vector:\n```rust\nlet mut v = vec![3, 1, 2];\nv.sort();\n```"]
                        }
                    }
                },
                "n-u2": {
                    "id": "n-u2",
                    "parent": "n-a1",
                    "children": ["n-a2"],
                    "message": {
                        "author": {"role": "user"},
                        "create_time": 1730000120.0,
                        "content": {
                            "content_type": "multimodal_text",
                            "parts": [
                                {"content_type": "image_asset_pointer", "asset_pointer": "file-service://img1"}
                            ]
                        },
                        "metadata": {
                            "attachments": [
                                {"id": "file-2", "name": "diagram.png"}
                            ]
                        }
                    }
                },
                "n-a2": {
                    "id": "n-a2",
                    "parent": "n-u2",
                    "children": [],
                    "message": {
                        "author": {"role": "assistant"},
                        "create_time": 1730000300.0,
                        "content": {
                            "content_type": "text",
                            "parts": ["Looks good, `sort_unstable` is also available when order of equal items does not matter."]
                        }
                    }
                }
            }
        },
        {
            "id": "cgpt-conv-cycle",
            "title": "Cyclic mapping guard",
            "create_time": 1730001000.0,
            "update_time": 1730001050.0,
            "current_node": "c-2",
            "mapping": {
                "c-1": {
                    "id": "c-1",
                    "parent": "c-2",
                    "children": ["c-2"],
                    "message": {
                        "author": {"role": "user"},
                        "create_time": 1730001010.0,
                        "content": {"content_type": "text", "parts": ["First node"]}
                    }
                },
                "c-2": {
                    "id": "c-2",
                    "parent": "c-1",
                    "children": ["c-1"],
                    "message": {
                        "author": {"role": "assistant"},
                        "create_time": 1730001020.0,
                        "content": {"content_type": "text", "parts": ["Second node"]}
                    }
                }
            }
        }
    ]);
    serde_json::to_vec_pretty(&data).unwrap()
}

fn claude_fixture_bytes() -> Vec<u8> {
    let data = json!([
        {
            "uuid": "claude-conv-1",
            "name": "Schema migration review",
            "created_at": "2026-10-01T08:00:00Z",
            "updated_at": "2026-10-01T08:15:00Z",
            "chat_messages": [
                {
                    "uuid": "m1",
                    "sender": "human",
                    "text": "Fallback text not used when content parts exist",
                    "content": [
                        {"type": "text", "text": "Please check this migration."}
                    ],
                    "created_at": "2026-10-01T08:00:05Z",
                    "attachments": [
                        {"file_name": "spec.txt"}
                    ],
                    "files": [
                        {"file_name": "spec.txt"},
                        {"file_name": "schema.sql"}
                    ]
                },
                {
                    "uuid": "m2",
                    "sender": "assistant",
                    "content": [
                        {"type": "thinking", "thinking": "Let me inspect the query."},
                        {"type": "text", "text": "Here is the updated statement:\n```sql\nALTER TABLE items ADD COLUMN active INTEGER NOT NULL DEFAULT 1;\n```"},
                        {"type": "tool_use", "name": "run_query", "input": {"sql": "SELECT 1"}},
                        {"type": "tool_result", "content": [{"type": "text", "text": "1"}]},
                        {"type": "text", "text": "The check passed."}
                    ],
                    "created_at": "2026-10-01T08:01:00Z"
                }
            ]
        },
        {
            "uuid": "claude-conv-2",
            "name": "",
            "created_at": "2026-10-02T09:00:00Z",
            "updated_at": "2026-10-02T09:05:00Z",
            "chat_messages": [
                {
                    "uuid": "m3",
                    "sender": "human",
                    "text": "Quick plain-text question",
                    "created_at": "2026-10-02T09:00:10Z"
                },
                {
                    "uuid": "m4",
                    "sender": "assistant",
                    "text": "Quick plain-text answer",
                    "created_at": "2026-10-02T09:00:20Z"
                }
            ]
        }
    ]);
    serde_json::to_vec_pretty(&data).unwrap()
}

#[test]
fn chatgpt_export_branch_following_plain_and_zip() {
    let dir = TempDir::new("chatgpt");
    let raw = chatgpt_fixture_bytes();

    let json_path = dir.path().join("conversations.json");
    fs::write(&json_path, &raw).unwrap();

    let zip_path = dir.path().join("chatgpt-export.zip");
    write_zip(
        &zip_path,
        &[
            ("__MACOSX/conversations.json", b"not json"),
            ("export/conversations.json", &raw),
        ],
    );

    for path in [&json_path, &zip_path] {
        let list = list_chatgpt_export(path).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "cgpt-conv-1");
        assert_eq!(list[0].title, "Sorting vectors in Rust");
        assert_eq!(list[0].created, "2024-10-27T03:33:20.000Z");
        assert_eq!(list[0].updated, "2024-10-27T03:38:20.000Z");
        assert_eq!(list[0].message_count, 4);

        let turns = read_chatgpt_export(path, "cgpt-conv-1").unwrap();
        assert_eq!(turns.len(), 4);

        assert_eq!(turns[0].speaker, TurnSpeaker::User);
        assert_eq!(
            turns[0].text,
            "How do I sort a Vec<i32> in place?\n[attachment: notes.md]"
        );

        assert_eq!(turns[1].speaker, TurnSpeaker::Assistant);
        assert!(turns[1].text.contains("```rust\nlet mut v = vec![3, 1, 2];\nv.sort();\n```"));

        assert_eq!(turns[2].speaker, TurnSpeaker::User);
        assert_eq!(turns[2].text, "[attachment: diagram.png]");

        assert_eq!(turns[3].speaker, TurnSpeaker::Assistant);
        assert!(turns[3].text.contains("sort_unstable"));

        // Abandoned branch and hidden/system/tool records must not appear.
        for turn in &turns {
            assert!(!turn.text.contains("Abandoned"));
            assert!(!turn.text.contains("Hidden system"));
            assert!(!turn.text.contains("Custom profile"));
            assert!(!turn.text.contains("Internal reasoning"));
            assert!(!turn.text.contains("print(sorted"));
        }

        // Cycle guard must terminate cleanly.
        let cyclic = read_chatgpt_export(path, "cgpt-conv-cycle").unwrap();
        assert_eq!(cyclic.len(), 2);
        assert_eq!(cyclic[0].text, "First node");
        assert_eq!(cyclic[1].text, "Second node");
    }

    let missing = read_chatgpt_export(&zip_path, "does-not-exist").unwrap_err();
    assert!(matches!(missing, SessionError::Unavailable(_)));
}

#[test]
fn claude_export_plain_and_zip() {
    let dir = TempDir::new("claude");
    let raw = claude_fixture_bytes();

    let json_path = dir.path().join("conversations.json");
    fs::write(&json_path, &raw).unwrap();

    let zip_path = dir.path().join("claude-export.zip");
    write_zip(&zip_path, &[("conversations.json", &raw)]);

    for path in [&json_path, &zip_path] {
        let list = list_claude_export(path).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "claude-conv-1");
        assert_eq!(list[0].title, "Schema migration review");
        assert_eq!(list[0].created, "2026-10-01T08:00:00Z");
        assert_eq!(list[0].updated, "2026-10-01T08:15:00Z");
        assert_eq!(list[0].message_count, 2);

        assert_eq!(list[1].id, "claude-conv-2");
        assert_eq!(list[1].title, "Untitled");
        assert_eq!(list[1].message_count, 2);

        let turns = read_claude_export(path, "claude-conv-1").unwrap();
        assert_eq!(turns.len(), 2);

        assert_eq!(turns[0].speaker, TurnSpeaker::User);
        assert_eq!(
            turns[0].text,
            "Please check this migration.\n[attachment: spec.txt]\n[attachment: schema.sql]"
        );

        assert_eq!(turns[1].speaker, TurnSpeaker::Assistant);
        assert!(turns[1]
            .text
            .contains("```sql\nALTER TABLE items ADD COLUMN active INTEGER NOT NULL DEFAULT 1;\n```"));
        assert!(turns[1].text.contains("[tool: run_query]"));
        assert!(turns[1].text.contains("The check passed."));
        assert!(!turns[1].text.contains("Let me inspect"));

        let legacy_turns = read_claude_export(path, "claude-conv-2").unwrap();
        assert_eq!(legacy_turns.len(), 2);
        assert_eq!(legacy_turns[0].text, "Quick plain-text question");
        assert_eq!(legacy_turns[1].text, "Quick plain-text answer");
    }
}

/// Lazy streaming generator that produces `total` conversations on the fly without ever
/// materializing the full JSON document in memory.
struct StreamingExportGenerator {
    total: usize,
    index: usize,
    finished: bool,
    buf: Vec<u8>,
    pos: usize,
    chatgpt: bool,
}

impl StreamingExportGenerator {
    fn chatgpt(total: usize) -> Self {
        Self {
            total,
            index: 0,
            finished: false,
            buf: b"[".to_vec(),
            pos: 0,
            chatgpt: true,
        }
    }

    fn claude(total: usize) -> Self {
        Self {
            total,
            index: 0,
            finished: false,
            buf: b"[".to_vec(),
            pos: 0,
            chatgpt: false,
        }
    }

    fn refill(&mut self) {
        self.buf.clear();
        self.pos = 0;
        if self.finished {
            return;
        }
        if self.index >= self.total {
            self.buf.push(b']');
            self.finished = true;
            return;
        }
        if self.index > 0 {
            self.buf.push(b',');
        }
        let i = self.index;
        let padding = "x".repeat(1024);
        let entry = if self.chatgpt {
            format!(
                "{{\"id\":\"conv-{i:04}\",\"title\":\"Topic {i}\",\"create_time\":1730000000,\"update_time\":1730000100,\"current_node\":\"a1\",\"mapping\":{{\"u1\":{{\"parent\":null,\"message\":{{\"author\":{{\"role\":\"user\"}},\"create_time\":1730000001,\"content\":{{\"content_type\":\"text\",\"parts\":[\"Question {i} {padding}\"]}}}}}},\"a1\":{{\"parent\":\"u1\",\"message\":{{\"author\":{{\"role\":\"assistant\"}},\"create_time\":1730000002,\"content\":{{\"content_type\":\"text\",\"parts\":[\"Answer {i} {padding}\"]}}}}}}}}}}"
            )
        } else {
            format!(
                "{{\"uuid\":\"claude-{i:04}\",\"name\":\"Topic {i}\",\"created_at\":\"2026-10-01T00:00:00Z\",\"updated_at\":\"2026-10-01T00:01:00Z\",\"chat_messages\":[{{\"sender\":\"human\",\"text\":\"Question {i} {padding}\",\"created_at\":\"2026-10-01T00:00:01Z\"}},{{\"sender\":\"assistant\",\"text\":\"Answer {i} {padding}\",\"created_at\":\"2026-10-01T00:00:02Z\"}}]}}"
            )
        };
        self.buf.extend_from_slice(entry.as_bytes());
        self.index += 1;
    }
}

impl Read for StreamingExportGenerator {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.buf.len() {
            self.refill();
        }
        if self.pos >= self.buf.len() {
            return Ok(0);
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

struct CountingReader<R> {
    inner: R,
    bytes_read: Arc<AtomicUsize>,
    max_chunk: Arc<AtomicUsize>,
}

impl<R> CountingReader<R> {
    fn new(inner: R) -> (Self, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let bytes_read = Arc::new(AtomicUsize::new(0));
        let max_chunk = Arc::new(AtomicUsize::new(0));
        (
            Self {
                inner,
                bytes_read: Arc::clone(&bytes_read),
                max_chunk: Arc::clone(&max_chunk),
            },
            bytes_read,
            max_chunk,
        )
    }
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.bytes_read.fetch_add(n, Ordering::Relaxed);
        self.max_chunk.fetch_max(n, Ordering::Relaxed);
        Ok(n)
    }
}

#[test]
fn large_exports_stream_without_loading_whole_file() {
    const COUNT: usize = 3_000;

    // ChatGPT: list all 3,000 conversations in streaming chunks.
    let (reader, total_chatgpt_bytes, max_chunk) =
        CountingReader::new(StreamingExportGenerator::chatgpt(COUNT));
    let summaries = list_chatgpt_json(reader).unwrap();
    assert_eq!(summaries.len(), COUNT);
    assert_eq!(summaries[0].id, "conv-0000");
    assert_eq!(summaries[COUNT - 1].id, "conv-2999");
    let total_bytes = total_chatgpt_bytes.load(Ordering::Relaxed);
    assert!(total_bytes > 6_000_000, "expected multi-megabyte stream");
    assert!(
        max_chunk.load(Ordering::Relaxed) <= 64 * 1024,
        "reader should consume bounded chunks, not the whole file at once"
    );

    // ChatGPT: reading conversation #5 stops early, well before EOF.
    let (reader, read_bytes, _) = CountingReader::new(StreamingExportGenerator::chatgpt(COUNT));
    let turns = read_chatgpt_json(reader, "conv-0004").unwrap();
    assert_eq!(turns.len(), 2);
    assert!(turns[0].text.starts_with("Question 4 "));
    assert!(turns[1].text.starts_with("Answer 4 "));
    let early_bytes = read_bytes.load(Ordering::Relaxed);
    assert!(
        early_bytes < total_bytes / 50,
        "expected early stop (< {}), read {} bytes",
        total_bytes / 50,
        early_bytes
    );

    // Claude: list all 3,000 and read early conversation.
    let (reader, total_claude_bytes, _) =
        CountingReader::new(StreamingExportGenerator::claude(COUNT));
    let claude_list = list_claude_json(reader).unwrap();
    assert_eq!(claude_list.len(), COUNT);
    let claude_total = total_claude_bytes.load(Ordering::Relaxed);

    let (reader, claude_early_bytes, _) =
        CountingReader::new(StreamingExportGenerator::claude(COUNT));
    let claude_turns = read_claude_json(reader, "claude-0004").unwrap();
    assert_eq!(claude_turns.len(), 2);
    assert!(claude_turns[0].text.starts_with("Question 4 "));
    assert!(
        claude_early_bytes.load(Ordering::Relaxed) < claude_total / 50,
        "expected early stop on Claude stream"
    );
}

#[test]
fn carry_over_tool_session_and_idempotence() {
    let dir = TempDir::new("carry-tool");
    let store_root = dir.path().join("claude-projects");
    let proj_dir = store_root.join("demo-repo");
    fs::create_dir_all(&proj_dir).unwrap();

    let session_file = proj_dir.join("11111111-1111-4111-8111-111111111111.jsonl");
    let rows = [
        json!({
            "type": "user",
            "timestamp": "2026-11-20T10:00:00.000Z",
            "message": {"role": "user", "content": "Inspect Cargo.toml"}
        }),
        json!({
            "type": "assistant",
            "timestamp": "2026-11-20T10:00:05.000Z",
            "message": {
                "role": "assistant",
                "content": [
                    {"type": "thinking", "thinking": "Reading file now"},
                    {"type": "text", "text": "Let me read Cargo.toml."},
                    {"type": "tool_use", "id": "tu_1", "name": "read_file", "input": {"path": "Cargo.toml"}}
                ]
            }
        }),
        json!({
            "type": "user",
            "timestamp": "2026-11-20T10:00:06.000Z",
            "message": {
                "role": "user",
                "content": [
                    {"type": "tool_result", "tool_use_id": "tu_1", "content": "[package]"}
                ]
            }
        }),
        json!({
            "type": "assistant",
            "timestamp": "2026-11-20T10:00:10.000Z",
            "message": {"role": "assistant", "content": "The crate uses edition 2021."}
        }),
    ];
    let mut raw = String::new();
    for row in &rows {
        raw.push_str(&serde_json::to_string(row).unwrap());
        raw.push('\n');
    }
    fs::write(&session_file, &raw).unwrap();
    let original_bytes = fs::read(&session_file).unwrap();

    let summary = SessionSummary {
        id: "a".repeat(64),
        harness: "Claude Code".to_string(),
        store: StoreKind::Account,
        home: store_root.to_string_lossy().into_owned(),
        session: "11111111-1111-4111-8111-111111111111".to_string(),
        title: "Inspect Cargo.toml".to_string(),
        date: "2026-11-20T10:00:00.000Z".to_string(),
        updated: "2026-11-20T10:00:10.000Z".to_string(),
        path: session_file.to_string_lossy().into_owned(),
        command: String::new(),
    };

    let target_dir = dir.path().join("eva-sessions");
    let opts = CarryOverOptions {
        workspace: "/home/user/demo-repo".to_string(),
        model: "local-demo".to_string(),
    };

    let first = carry_over(
        CarryOverSource::Tool {
            summary: &summary,
            allowed_root: &store_root,
        },
        &target_dir,
        &opts,
    )
    .unwrap();

    assert_eq!(
        first.id,
        carry_over_id("Claude Code", "11111111-1111-4111-8111-111111111111")
    );
    assert_eq!(first.source_tool, "Claude Code");
    assert_eq!(first.source_id, "11111111-1111-4111-8111-111111111111");
    assert_eq!(first.source_title, "Inspect Cargo.toml");
    // Provenance system message + 3 text turns (tool_result-only user turn is skipped).
    assert_eq!(first.message_count, 4);

    // Original file is never modified.
    assert_eq!(fs::read(&session_file).unwrap(), original_bytes);

    // Carried session loads cleanly via eva-harness and can be continued.
    let mut loaded = Session::load(&target_dir, &first.id).unwrap();
    assert_eq!(loaded.workspace(), Some("/home/user/demo-repo"));
    assert_eq!(loaded.model(), Some("local-demo"));
    assert_eq!(loaded.messages().len(), 4);

    match &loaded.messages()[0] {
        Message::System { content } => {
            assert!(content.contains("Claude Code"));
            assert!(content.contains("11111111-1111-4111-8111-111111111111"));
            assert!(content.contains("Inspect Cargo.toml"));
        }
        other => panic!("expected provenance system message, got {other:?}"),
    }
    assert_eq!(loaded.messages()[1], Message::user("Inspect Cargo.toml"));
    match &loaded.messages()[2] {
        Message::Assistant {
            content,
            reasoning,
            tool_calls,
            ..
        } => {
            assert_eq!(content, "Let me read Cargo.toml.\n[tool: read_file]");
            assert!(reasoning.is_none());
            assert!(tool_calls.is_empty());
        }
        other => panic!("expected assistant message, got {other:?}"),
    }
    assert_eq!(
        loaded.messages()[3],
        Message::assistant("The crate uses edition 2021.", None, Vec::new())
    );

    // Idempotence: carrying the same session over twice returns the same result and makes no duplicate.
    let before_bytes = fs::read(&first.path).unwrap();
    let second = carry_over(
        CarryOverSource::Tool {
            summary: &summary,
            allowed_root: &store_root,
        },
        &target_dir,
        &opts,
    )
    .unwrap();
    assert_eq!(second, first);
    assert_eq!(fs::read(&first.path).unwrap(), before_bytes);

    let files: Vec<_> = fs::read_dir(&target_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(files.len(), 1);

    // Continuing the loaded session appends cleanly.
    loaded.append_message(Message::user("Continue from here")).unwrap();
    let reloaded = Session::load(&target_dir, &first.id).unwrap();
    assert_eq!(reloaded.messages().len(), 5);
}

#[test]
fn carry_over_chatgpt_and_claude_exports() {
    let dir = TempDir::new("carry-exports");
    let target_dir = dir.path().join("eva-sessions");
    let opts = CarryOverOptions {
        workspace: "/home/user/demo-repo".to_string(),
        model: "local-demo".to_string(),
    };

    let cgpt_zip = dir.path().join("chatgpt.zip");
    write_zip(&cgpt_zip, &[("conversations.json", &chatgpt_fixture_bytes())]);
    let cgpt_original = fs::read(&cgpt_zip).unwrap();

    let cgpt_carried = carry_over(
        CarryOverSource::ChatGptExport {
            path: &cgpt_zip,
            conversation_id: "cgpt-conv-1",
        },
        &target_dir,
        &opts,
    )
    .unwrap();
    assert_eq!(cgpt_carried.source_tool, "ChatGPT");
    assert_eq!(cgpt_carried.source_id, "cgpt-conv-1");
    assert_eq!(cgpt_carried.source_title, "Sorting vectors in Rust");
    assert_eq!(cgpt_carried.message_count, 5); // 1 provenance + 4 turns
    assert_eq!(fs::read(&cgpt_zip).unwrap(), cgpt_original);

    // Idempotent second call.
    let cgpt_again = carry_over(
        CarryOverSource::ChatGptExport {
            path: &cgpt_zip,
            conversation_id: "cgpt-conv-1",
        },
        &target_dir,
        &opts,
    )
    .unwrap();
    assert_eq!(cgpt_again, cgpt_carried);

    let claude_zip = dir.path().join("claude.zip");
    write_zip(&claude_zip, &[("conversations.json", &claude_fixture_bytes())]);
    let claude_original = fs::read(&claude_zip).unwrap();

    let claude_carried = carry_over(
        CarryOverSource::ClaudeExport {
            path: &claude_zip,
            conversation_id: "claude-conv-1",
        },
        &target_dir,
        &opts,
    )
    .unwrap();
    assert_eq!(claude_carried.source_tool, "Claude");
    assert_eq!(claude_carried.source_id, "claude-conv-1");
    assert_eq!(claude_carried.source_title, "Schema migration review");
    assert_eq!(claude_carried.message_count, 3); // 1 provenance + 2 turns
    assert_eq!(fs::read(&claude_zip).unwrap(), claude_original);

    // Verify loaded Claude session contains provenance, code block, and one-line tool note.
    let loaded = Session::load(&target_dir, &claude_carried.id).unwrap();
    assert_eq!(loaded.messages().len(), 3);
    match &loaded.messages()[0] {
        Message::System { content } => {
            assert!(content.contains("Claude"));
            assert!(content.contains("claude-conv-1"));
            assert!(content.contains("Schema migration review"));
        }
        other => panic!("expected system provenance message, got {other:?}"),
    }
    match &loaded.messages()[2] {
        Message::Assistant {
            content,
            tool_calls,
            ..
        } => {
            assert!(content.contains("```sql\nALTER TABLE items ADD COLUMN active INTEGER NOT NULL DEFAULT 1;\n```"));
            assert!(content.contains("[tool: run_query]"));
            assert!(tool_calls.is_empty());
        }
        other => panic!("expected assistant message, got {other:?}"),
    }

    // Distinct deterministic IDs across tools even for identical original IDs.
    assert_ne!(
        carry_over_id("ChatGPT", "same-id"),
        carry_over_id("Claude", "same-id")
    );
}

//! Structured multi-question batches, interactive gate trait, and multi-harness normalizers.
//!
//! Normalizes question tool payloads from Eva's native `ask_user`, OMP classic structured `ask`,
//! OMP 19.x HTML-form `<fieldset>/<legend>/<input>` `ask`, and Claude Code `AskUserQuestion`
//! into a single canonical [`QuestionBatch`] shape.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use serde::{Deserialize, Serialize};
use serde_json::Value;

fn default_true() -> bool {
    true
}

/// One selectable option inside a [`QuestionItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub recommended: bool,
}

/// A single structured question inside a [`QuestionBatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default = "default_true")]
    pub allow_other: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
}

/// An atomic batch of 1..N clarifying questions presented together to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionBatch {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String>,
    pub questions: Vec<QuestionItem>,
}

/// The user's answer to one [`QuestionItem`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    pub question_id: String,
    #[serde(default)]
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_text: Option<String>,
}

/// The user's atomic response to a [`QuestionBatch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionBatchResponse {
    pub batch_id: String,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub answers: Vec<QuestionAnswer>,
}

/// Boxed `Send` future returned by [`QuestionGate::ask`].
pub type QuestionFuture<'a> =
    Pin<Box<dyn Future<Output = Result<QuestionBatchResponse, String>> + Send + 'a>>;

/// Interactive gate that presents a [`QuestionBatch`] to the user and awaits their answers.
///
/// Object-safe async interface (`Arc<dyn QuestionGate>`) with zero external async crate
/// dependencies. Callers in async contexts can `.await` `gate.ask(batch)`, while synchronous
/// harness tool calls use [`QuestionGate::ask_blocking`].
pub trait QuestionGate: Send + Sync {
    /// Present `batch` to the user and resolve with their structured answers (or an error).
    fn ask(&self, batch: QuestionBatch) -> QuestionFuture<'_>;

    /// Blocking bridge for synchronous tool execution inside [`crate::Harness`].
    fn ask_blocking(&self, batch: QuestionBatch) -> Result<QuestionBatchResponse, String> {
        block_on_future(self.ask(batch))
    }
}

/// Default non-interactive [`QuestionGate`] that fails cleanly instead of blocking forever.
#[derive(Debug, Clone)]
pub struct AutoDeclineQuestionGate {
    reason: String,
}

impl Default for AutoDeclineQuestionGate {
    fn default() -> Self {
        Self {
            reason: "Interactive questions are not available in this non-interactive session."
                .to_string(),
        }
    }
}

impl AutoDeclineQuestionGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_reason(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl QuestionGate for AutoDeclineQuestionGate {
    fn ask(&self, _batch: QuestionBatch) -> QuestionFuture<'_> {
        let msg = self.reason.clone();
        Box::pin(async move { Err(msg) })
    }
}

/// Closure-backed [`QuestionGate`] convenience adapter for tests and synchronous hosts.
pub struct FnQuestionGate<F>
where
    F: Fn(QuestionBatch) -> Result<QuestionBatchResponse, String> + Send + Sync,
{
    func: F,
}

impl<F> FnQuestionGate<F>
where
    F: Fn(QuestionBatch) -> Result<QuestionBatchResponse, String> + Send + Sync,
{
    pub fn new(func: F) -> Self {
        Self { func }
    }
}

impl<F> QuestionGate for FnQuestionGate<F>
where
    F: Fn(QuestionBatch) -> Result<QuestionBatchResponse, String> + Send + Sync,
{
    fn ask(&self, batch: QuestionBatch) -> QuestionFuture<'_> {
        let out = (self.func)(batch);
        Box::pin(async move { out })
    }
}

struct ThreadWaker {
    thread: Thread,
}

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.thread.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.thread.unpark();
    }
}

/// Minimal pure-std single-future executor used by [`QuestionGate::ask_blocking`].
pub fn block_on_future<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(ThreadWaker {
        thread: thread::current(),
    }));
    let mut cx = Context::from_waker(&waker);
    let mut fut = Box::pin(future);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => thread::park(),
        }
    }
}

static NEXT_BATCH_SEQ: AtomicU64 = AtomicU64::new(1);

/// Generate a monotonic batch identifier when a caller omits `id`.
pub fn next_question_batch_id() -> String {
    let seq = NEXT_BATCH_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("qbatch-{seq}")
}

fn non_empty_str<'a>(val: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| val.get(*k).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bool_field(val: &Value, keys: &[&str], default: bool) -> bool {
    keys.iter()
        .find_map(|k| val.get(*k).and_then(Value::as_bool))
        .unwrap_or(default)
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Normalize structured question arguments from Eva `ask_user`, OMP classic `ask`, or Claude Code
/// `AskUserQuestion` into a canonical [`QuestionBatch`].
///
/// Handles `questions[]` items using either `prompt` or `question`, `multi_select` / `multiSelect`
/// / `multi`, integer `recommended` option index or per-option `recommended`/`checked` flags,
/// `header`, `options` (objects or plain strings), `allow_other`/`allowOther`/`allow_custom`, and
/// `placeholder`.
pub fn normalize_structured_questions(args: &Value) -> Option<QuestionBatch> {
    let obj = args.as_object()?;
    let raw_questions = obj.get("questions")?.as_array()?;
    if raw_questions.is_empty() {
        return None;
    }

    let mut questions = Vec::with_capacity(raw_questions.len());
    for (idx, q) in raw_questions.iter().enumerate() {
        let Some(prompt) = non_empty_str(q, &["prompt", "question", "text"]) else {
            continue;
        };
        let header = non_empty_str(q, &["header", "label", "title"]).map(str::to_string);
        let id = non_empty_str(q, &["id", "name"])
            .map(str::to_string)
            .or_else(|| {
                header
                    .as_deref()
                    .map(slugify)
                    .filter(|s| !s.is_empty())
            })
            // Two questions under one heading are still two.
            .filter(|id| questions.iter().all(|other: &QuestionItem| other.id != *id))
            .unwrap_or_else(|| format!("q{}", idx + 1));

        let multi_select = bool_field(q, &["multi_select", "multiSelect", "multi"], false);
        let allow_other = bool_field(
            q,
            &["allow_other", "allowOther", "allow_custom", "allowCustom"],
            true,
        );
        let placeholder = non_empty_str(q, &["placeholder"]).map(str::to_string);
        let recommended_idx = q
            .get("recommended")
            .and_then(Value::as_u64)
            .map(|n| n as usize);

        let mut options = Vec::new();
        if let Some(raw_opts) = q.get("options").and_then(Value::as_array) {
            for (opt_idx, opt) in raw_opts.iter().enumerate() {
                if let Some(s) = opt.as_str() {
                    let label = s.trim();
                    if label.is_empty() {
                        continue;
                    }
                    options.push(QuestionOption {
                        id: label.to_string(),
                        label: label.to_string(),
                        description: None,
                        recommended: recommended_idx == Some(opt_idx),
                    });
                    continue;
                }
                let Some(label) = non_empty_str(opt, &["label", "text", "title", "value", "id"])
                else {
                    continue;
                };
                let opt_id = non_empty_str(opt, &["id", "value"])
                    .unwrap_or(label)
                    .to_string();
                let description = non_empty_str(opt, &["description", "preview"]).map(str::to_string);
                let recommended = bool_field(opt, &["recommended", "checked", "default"], false)
                    || recommended_idx == Some(opt_idx);
                options.push(QuestionOption {
                    id: opt_id,
                    label: label.to_string(),
                    description,
                    recommended,
                });
            }
        }

        questions.push(QuestionItem {
            id,
            header,
            prompt: prompt.to_string(),
            options,
            multi_select,
            allow_other,
            placeholder,
        });
    }

    if questions.is_empty() {
        return None;
    }

    let title = non_empty_str(args, &["title", "i", "intent"]).map(str::to_string);
    let intro = non_empty_str(args, &["intro", "description", "context"]).map(str::to_string);
    let id = non_empty_str(args, &["id", "batch_id"])
        .map(str::to_string)
        .or_else(|| {
            title
                .as_deref()
                .map(slugify)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "questions".to_string());

    Some(QuestionBatch {
        id,
        title,
        intro,
        questions,
    })
}

/// Normalize any supported question tool argument object (structured `questions[]` OR OMP 19.x
/// HTML-form `html` string) into a canonical [`QuestionBatch`].
pub fn normalize_question_tool_args(args: &Value) -> Option<QuestionBatch> {
    if let Some(batch) = normalize_structured_questions(args) {
        return Some(batch);
    }
    let html = non_empty_str(args, &["html"])?;
    let title = non_empty_str(args, &["title", "i", "intent"]);
    let mut batch = normalize_html_form_questions(html, title)?;
    if let Some(explicit_id) = non_empty_str(args, &["id", "batch_id"]) {
        batch.id = explicit_id.to_string();
    }
    Some(batch)
}

/// Pure-Rust parser turning an OMP 19.x HTML `<form>` (`<fieldset>`, `<legend>`, `<label>`,
/// `<input type="radio|checkbox|text|date" ...>`, `<textarea>`) into a clean [`QuestionBatch`].
pub fn normalize_html_form_questions(html: &str, title: Option<&str>) -> Option<QuestionBatch> {
    let trimmed = html.trim();
    if trimmed.is_empty() {
        return None;
    }

    let fieldsets = extract_element_blocks(trimmed, "fieldset");
    let intro = extract_intro_outside_fieldsets(trimmed);
    let mut questions = Vec::new();

    if !fieldsets.is_empty() {
        for (idx, fs_inner) in fieldsets.iter().enumerate() {
            if let Some(item) = parse_fieldset_question(fs_inner, idx) {
                questions.push(item);
            }
        }
    } else {
        questions = parse_unwrapped_form_questions(trimmed);
    }

    if questions.is_empty() {
        return None;
    }

    let clean_title = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let id = clean_title
        .as_deref()
        .map(slugify)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "questions".to_string());

    Some(QuestionBatch {
        id,
        title: clean_title,
        intro,
        questions,
    })
}

#[derive(Debug, Clone)]
struct ParsedTag {
    name: String,
    is_close: bool,
    attrs: BTreeMap<String, Option<String>>,
    start: usize,
    end: usize,
}

fn find_next_tag(s: &str, from: usize) -> Option<ParsedTag> {
    let bytes = s.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip HTML comments <!-- ... -->
        if s[i..].starts_with("<!--") {
            if let Some(end_c) = s[i + 4..].find("-->") {
                i = i + 4 + end_c + 3;
                continue;
            }
            return None;
        }
        let start = i;
        let mut j = i + 1;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let is_close = if j < bytes.len() && bytes[j] == b'/' {
            j += 1;
            true
        } else {
            false
        };
        let name_start = j;
        while j < bytes.len()
            && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'-' || bytes[j] == b'_')
        {
            j += 1;
        }
        if j == name_start {
            i += 1;
            continue;
        }
        let name = s[name_start..j].to_ascii_lowercase();

        // Find matching '>' respecting quoted attribute values
        let mut quote: Option<u8> = None;
        let attr_start = j;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                let raw_attrs = &s[attr_start..j];
                let attrs = if is_close {
                    BTreeMap::new()
                } else {
                    parse_html_attrs(raw_attrs)
                };
                return Some(ParsedTag {
                    name,
                    is_close,
                    attrs,
                    start,
                    end: j + 1,
                });
            }
            j += 1;
        }
        return None;
    }
    None
}

fn parse_html_attrs(raw: &str) -> BTreeMap<String, Option<String>> {
    let mut attrs = BTreeMap::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == key_start {
            i += 1;
            continue;
        }
        let key = raw[key_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let val = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let v_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let v = decode_html_entities(&raw[v_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
                v
            } else {
                let v_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                    i += 1;
                }
                decode_html_entities(&raw[v_start..i])
            };
            attrs.insert(key, Some(val));
        } else {
            attrs.insert(key, None);
        }
    }
    attrs
}

fn extract_element_blocks(html: &str, tag_name: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut pos = 0;
    while let Some(open) = find_next_tag(html, pos) {
        if !open.is_close && open.name == tag_name {
            let content_start = open.end;
            let mut depth = 1usize;
            let mut scan = open.end;
            let mut found_end = None;
            while let Some(t) = find_next_tag(html, scan) {
                if t.name == tag_name {
                    if t.is_close {
                        depth -= 1;
                        if depth == 0 {
                            found_end = Some((t.start, t.end));
                            break;
                        }
                    } else {
                        depth += 1;
                    }
                }
                scan = t.end;
            }
            if let Some((close_start, close_end)) = found_end {
                blocks.push(html[content_start..close_start].to_string());
                pos = close_end;
                continue;
            } else {
                blocks.push(html[content_start..].to_string());
                break;
            }
        }
        pos = open.end;
    }
    blocks
}

fn extract_intro_outside_fieldsets(html: &str) -> Option<String> {
    let mut stripped = String::with_capacity(html.len());
    let mut pos = 0;
    let mut fs_depth = 0usize;
    let mut last_copy = 0usize;
    while let Some(tag) = find_next_tag(html, pos) {
        if tag.name == "fieldset" {
            if !tag.is_close {
                if fs_depth == 0 {
                    stripped.push_str(&html[last_copy..tag.start]);
                }
                fs_depth += 1;
            } else if fs_depth > 0 {
                fs_depth -= 1;
                if fs_depth == 0 {
                    last_copy = tag.end;
                }
            }
        }
        pos = tag.end;
    }
    if fs_depth == 0 && last_copy < html.len() {
        stripped.push_str(&html[last_copy..]);
    }

    let paragraphs: Vec<String> = extract_element_blocks(&stripped, "p")
        .into_iter()
        .map(|p| clean_html_text(&p))
        .filter(|s| !s.is_empty())
        .collect();
    if !paragraphs.is_empty() {
        return Some(paragraphs.join("\n"));
    }
    None
}

fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(rel_semi) = input[i..].find(';') {
                if rel_semi > 1 && rel_semi <= 12 {
                    let entity = &input[i + 1..i + rel_semi];
                    let decoded = match entity {
                        "amp" => Some("&".to_string()),
                        "lt" => Some("<".to_string()),
                        "gt" => Some(">".to_string()),
                        "quot" => Some("\"".to_string()),
                        "apos" => Some("'".to_string()),
                        "nbsp" => Some(" ".to_string()),
                        e if e.starts_with("#x") || e.starts_with("#X") => {
                            u32::from_str_radix(&e[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                                .map(|c| c.to_string())
                        }
                        e if e.starts_with('#') => e[1..]
                            .parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string()),
                        _ => None,
                    };
                    if let Some(ch) = decoded {
                        out.push_str(&ch);
                        i += rel_semi + 1;
                        continue;
                    }
                }
            }
        }
        if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(tag) = find_next_tag(input, pos) {
        out.push_str(&input[pos..tag.start]);
        if matches!(tag.name.as_str(), "br" | "p" | "div" | "li") {
            out.push(' ');
        }
        pos = tag.end;
    }
    out.push_str(&input[pos..]);
    out
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_html_text(input: &str) -> String {
    collapse_whitespace(&decode_html_entities(&strip_html_tags(input)))
}

fn extract_label_and_description(label_inner: &str) -> (String, Option<String>) {
    // If the label contains a <small>...</small> element, treat it as option description.
    let small_blocks = extract_element_blocks(label_inner, "small");
    if small_blocks.is_empty() {
        return (clean_html_text(label_inner), None);
    }
    let desc = small_blocks
        .iter()
        .map(|b| clean_html_text(b))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    // Strip <small>...</small> from main text
    let mut main = String::with_capacity(label_inner.len());
    let mut pos = 0;
    let mut depth = 0usize;
    let mut last_copy = 0usize;
    while let Some(tag) = find_next_tag(label_inner, pos) {
        if tag.name == "small" {
            if !tag.is_close {
                if depth == 0 {
                    main.push_str(&label_inner[last_copy..tag.start]);
                }
                depth += 1;
            } else if depth > 0 {
                depth -= 1;
                if depth == 0 {
                    last_copy = tag.end;
                }
            }
        }
        pos = tag.end;
    }
    if depth == 0 && last_copy < label_inner.len() {
        main.push_str(&label_inner[last_copy..]);
    }
    let label = clean_html_text(&main);
    let description = if desc.is_empty() { None } else { Some(desc) };
    (label, description)
}

#[derive(Debug, Clone)]
struct ParsedHtmlControl {
    kind: String, // radio | checkbox | text | date | textarea
    name: Option<String>,
    value: Option<String>,
    label: String,
    description: Option<String>,
    placeholder: Option<String>,
    checked: bool,
}

fn collect_html_controls(fragment: &str) -> Vec<ParsedHtmlControl> {
    let mut controls = Vec::new();
    // Map <label for="id"> text in case inputs are siblings of their labels
    let mut labels_by_for: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    let mut pos = 0;
    while let Some(tag) = find_next_tag(fragment, pos) {
        if !tag.is_close && tag.name == "label" {
            if let Some(Some(for_id)) = tag.attrs.get("for") {
                if let Some(end_tag) = find_closing_tag(fragment, tag.end, "label") {
                    let inner = &fragment[tag.end..end_tag.start];
                    labels_by_for.insert(for_id.clone(), extract_label_and_description(inner));
                }
            }
        }
        pos = tag.end;
    }

    // Track byte ranges consumed inside wrapped <label>...</label> so we don't double-parse
    let mut consumed_ranges: Vec<(usize, usize)> = Vec::new();
    pos = 0;
    while let Some(tag) = find_next_tag(fragment, pos) {
        if !tag.is_close && tag.name == "label" {
            if let Some(end_tag) = find_closing_tag(fragment, tag.end, "label") {
                let inner = &fragment[tag.end..end_tag.start];
                let mut inner_pos = 0;
                let mut found_control = false;
                while let Some(it) = find_next_tag(inner, inner_pos) {
                    if !it.is_close && it.name == "input" {
                        let (label_text, desc) = extract_label_and_description(inner);
                        if let Some(ctrl) = build_input_control(&it, label_text, desc) {
                            controls.push(ctrl);
                            found_control = true;
                        }
                    } else if !it.is_close && it.name == "textarea" {
                        let (label_text, desc) = extract_label_and_description(inner);
                        controls.push(build_textarea_control(&it, label_text, desc));
                        found_control = true;
                    }
                    inner_pos = it.end;
                }
                if found_control {
                    consumed_ranges.push((tag.start, end_tag.end));
                    pos = end_tag.end;
                    continue;
                }
            }
        }
        pos = tag.end;
    }

    // Collect any standalone <input> or <textarea> not wrapped by a <label>
    pos = 0;
    while let Some(tag) = find_next_tag(fragment, pos) {
        let in_consumed = consumed_ranges
            .iter()
            .any(|(s, e)| tag.start >= *s && tag.start < *e);
        if !in_consumed && !tag.is_close {
            if tag.name == "input" {
                let (label_text, desc) = tag
                    .attrs
                    .get("id")
                    .and_then(|v| v.as_ref())
                    .and_then(|id| labels_by_for.get(id))
                    .cloned()
                    .unwrap_or_default();
                if let Some(ctrl) = build_input_control(&tag, label_text, desc) {
                    controls.push(ctrl);
                }
            } else if tag.name == "textarea" {
                let (label_text, desc) = tag
                    .attrs
                    .get("id")
                    .and_then(|v| v.as_ref())
                    .and_then(|id| labels_by_for.get(id))
                    .cloned()
                    .unwrap_or_default();
                controls.push(build_textarea_control(&tag, label_text, desc));
            }
        }
        pos = tag.end;
    }

    controls
}

fn find_closing_tag(s: &str, from: usize, tag_name: &str) -> Option<ParsedTag> {
    let mut scan = from;
    let mut depth = 1usize;
    while let Some(t) = find_next_tag(s, scan) {
        if t.name == tag_name {
            if t.is_close {
                depth -= 1;
                if depth == 0 {
                    return Some(t);
                }
            } else {
                depth += 1;
            }
        }
        scan = t.end;
    }
    None
}

fn attr_string(tag: &ParsedTag, key: &str) -> Option<String> {
    tag.attrs
        .get(key)
        .and_then(|v| v.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn build_input_control(
    tag: &ParsedTag,
    label: String,
    description: Option<String>,
) -> Option<ParsedHtmlControl> {
    let kind = attr_string(tag, "type")
        .unwrap_or_else(|| "text".to_string())
        .to_ascii_lowercase();
    if matches!(kind.as_str(), "submit" | "button" | "reset" | "hidden") {
        return None;
    }
    let name = attr_string(tag, "name");
    let value = attr_string(tag, "value");
    let placeholder = attr_string(tag, "placeholder");
    let checked = tag.attrs.contains_key("checked");
    Some(ParsedHtmlControl {
        kind,
        name,
        value,
        label,
        description,
        placeholder,
        checked,
    })
}

fn build_textarea_control(
    tag: &ParsedTag,
    label: String,
    description: Option<String>,
) -> ParsedHtmlControl {
    ParsedHtmlControl {
        kind: "textarea".to_string(),
        name: attr_string(tag, "name"),
        value: None,
        label,
        description,
        placeholder: attr_string(tag, "placeholder"),
        checked: false,
    }
}

fn parse_fieldset_question(fieldset_inner: &str, idx: usize) -> Option<QuestionItem> {
    let legend = extract_element_blocks(fieldset_inner, "legend")
        .into_iter()
        .map(|l| clean_html_text(&l))
        .find(|s| !s.is_empty());

    let controls = collect_html_controls(fieldset_inner);
    if legend.is_none() && controls.is_empty() {
        return None;
    }

    let mut options = Vec::new();
    let mut multi_select = false;
    let mut has_free_text = false;
    let mut primary_name: Option<String> = None;
    let mut fallback_name: Option<String> = None;
    let mut placeholder: Option<String> = None;
    let mut first_label: Option<String> = None;

    for ctrl in &controls {
        if first_label.is_none() && !ctrl.label.is_empty() {
            first_label = Some(ctrl.label.clone());
        }
        match ctrl.kind.as_str() {
            "radio" | "checkbox" => {
                if ctrl.kind == "checkbox" {
                    multi_select = true;
                }
                if primary_name.is_none() {
                    primary_name = ctrl.name.clone();
                }
                let opt_label = if !ctrl.label.is_empty() {
                    ctrl.label.clone()
                } else if let Some(ref v) = ctrl.value {
                    v.clone()
                } else {
                    continue;
                };
                let opt_id = ctrl.value.clone().unwrap_or_else(|| opt_label.clone());
                options.push(QuestionOption {
                    id: opt_id,
                    label: opt_label,
                    description: ctrl.description.clone(),
                    recommended: ctrl.checked,
                });
            }
            "text" | "date" | "textarea" | "email" | "url" | "number" => {
                has_free_text = true;
                if fallback_name.is_none() {
                    fallback_name = ctrl.name.clone();
                }
                if placeholder.is_none() {
                    placeholder = ctrl.placeholder.clone().or_else(|| {
                        if ctrl.kind == "date" {
                            Some("YYYY-MM-DD".to_string())
                        } else if !ctrl.label.is_empty() && legend.is_some() {
                            Some(ctrl.label.clone())
                        } else {
                            None
                        }
                    });
                }
            }
            _ => {}
        }
    }

    let prompt = legend
        .or(first_label)
        .or_else(|| primary_name.clone())
        .or_else(|| fallback_name.clone())?;
    let id = primary_name
        .or(fallback_name)
        .unwrap_or_else(|| format!("q{}", idx + 1));
    let allow_other = if options.is_empty() {
        true
    } else {
        has_free_text || true
    };

    Some(QuestionItem {
        id,
        header: None,
        prompt,
        options,
        multi_select,
        allow_other,
        placeholder,
    })
}

fn parse_unwrapped_form_questions(html: &str) -> Vec<QuestionItem> {
    let controls = collect_html_controls(html);
    if controls.is_empty() {
        return Vec::new();
    }
    let mut order: Vec<String> = Vec::new();
    let mut grouped: BTreeMap<String, Vec<ParsedHtmlControl>> = BTreeMap::new();
    for (idx, ctrl) in controls.into_iter().enumerate() {
        let key = ctrl
            .name
            .clone()
            .unwrap_or_else(|| format!("q{}", idx + 1));
        if !grouped.contains_key(&key) {
            order.push(key.clone());
        }
        grouped.entry(key).or_default().push(ctrl);
    }

    let mut items = Vec::new();
    for key in order {
        let ctrls = grouped.remove(&key).unwrap_or_default();
        let mut options = Vec::new();
        let mut multi_select = false;
        let mut placeholder = None;
        let mut prompt = key.clone();
        for c in &ctrls {
            match c.kind.as_str() {
                "radio" | "checkbox" => {
                    if c.kind == "checkbox" {
                        multi_select = true;
                    }
                    let label = if !c.label.is_empty() {
                        c.label.clone()
                    } else if let Some(ref v) = c.value {
                        v.clone()
                    } else {
                        continue;
                    };
                    let id = c.value.clone().unwrap_or_else(|| label.clone());
                    options.push(QuestionOption {
                        id,
                        label,
                        description: c.description.clone(),
                        recommended: c.checked,
                    });
                }
                _ => {
                    if !c.label.is_empty() {
                        prompt = c.label.clone();
                    }
                    if placeholder.is_none() {
                        placeholder = c.placeholder.clone().or_else(|| {
                            if c.kind == "date" {
                                Some("YYYY-MM-DD".to_string())
                            } else {
                                None
                            }
                        });
                    }
                }
            }
        }
        items.push(QuestionItem {
            id: key,
            header: None,
            prompt,
            options,
            multi_select,
            allow_other: true,
            placeholder,
        });
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_omp_classic_ask_schema() {
        let args = json!({
            "i": "Delivery preferences",
            "questions": [
                {
                    "id": "delivery",
                    "header": "Delivery",
                    "question": "How should this change be delivered?",
                    "options": [
                        { "label": "PR", "description": "Open a pull request" },
                        { "label": "Commit", "description": "Commit directly to branch" }
                    ],
                    "multi": false,
                    "recommended": 0
                },
                {
                    "id": "checks",
                    "header": "Checks",
                    "question": "Which checks should run?",
                    "options": [
                        { "label": "Unit tests" },
                        { "label": "Lint" }
                    ],
                    "multi": true
                }
            ]
        });

        let batch = normalize_structured_questions(&args).expect("normalized batch");
        assert_eq!(batch.title.as_deref(), Some("Delivery preferences"));
        assert_eq!(batch.questions.len(), 2);

        let q0 = &batch.questions[0];
        assert_eq!(q0.id, "delivery");
        assert_eq!(q0.header.as_deref(), Some("Delivery"));
        assert_eq!(q0.prompt, "How should this change be delivered?");
        assert!(!q0.multi_select);
        assert!(q0.allow_other);
        assert_eq!(q0.options.len(), 2);
        assert!(q0.options[0].recommended);
        assert!(!q0.options[1].recommended);
        assert_eq!(q0.options[0].description.as_deref(), Some("Open a pull request"));

        let q1 = &batch.questions[1];
        assert_eq!(q1.id, "checks");
        assert!(q1.multi_select);
    }

    #[test]
    fn normalizes_claude_ask_user_question_schema() {
        let args = json!({
            "questions": [
                {
                    "header": "Auth",
                    "question": "Which auth flow should we support?",
                    "multiSelect": true,
                    "options": [
                        { "label": "OAuth", "description": "Browser PKCE" },
                        { "label": "API key", "description": "Header token" }
                    ]
                }
            ]
        });

        let batch = normalize_structured_questions(&args).expect("claude batch");
        assert_eq!(batch.questions.len(), 1);
        let q = &batch.questions[0];
        assert_eq!(q.id, "auth");
        assert_eq!(q.header.as_deref(), Some("Auth"));
        assert!(q.multi_select);
        assert_eq!(q.options.len(), 2);
        assert_eq!(q.options[0].label, "OAuth");
    }

    #[test]
    fn normalizes_omp_19_html_form_with_radio_checkbox_date_and_textarea() {
        let html = r#"
        <form>
          <p>Clarifying scope before editing files.</p>
          <fieldset>
            <legend>How should errors be surfaced?</legend>
            <label><input type="radio" name="errors" value="toast" checked>Inline banner <small>Non-blocking status</small></label>
            <label><input type="radio" name="errors" value="modal">Blocking dialog</label>
          </fieldset>
          <fieldset>
            <legend>Which targets should be tested?</legend>
            <label><input type="checkbox" name="targets" value="unit" checked>Unit &amp; integration</label>
            <label><input type="checkbox" name="targets" value="e2e">End-to-end</label>
            <textarea name="notes" placeholder="Additional test notes"></textarea>
          </fieldset>
          <fieldset>
            <legend>Target release date?</legend>
            <input type="date" name="release_date">
          </fieldset>
        </form>
        "#;

        let batch = normalize_html_form_questions(html, Some("Release scope")).expect("html batch");
        assert_eq!(batch.id, "release-scope");
        assert_eq!(batch.title.as_deref(), Some("Release scope"));
        assert_eq!(
            batch.intro.as_deref(),
            Some("Clarifying scope before editing files.")
        );
        assert_eq!(batch.questions.len(), 3);

        let q0 = &batch.questions[0];
        assert_eq!(q0.id, "errors");
        assert_eq!(q0.prompt, "How should errors be surfaced?");
        assert!(!q0.multi_select);
        assert_eq!(q0.options.len(), 2);
        assert_eq!(q0.options[0].id, "toast");
        assert_eq!(q0.options[0].label, "Inline banner");
        assert_eq!(q0.options[0].description.as_deref(), Some("Non-blocking status"));
        assert!(q0.options[0].recommended);
        assert!(!q0.options[1].recommended);

        let q1 = &batch.questions[1];
        assert_eq!(q1.id, "targets");
        assert!(q1.multi_select);
        assert!(q1.allow_other);
        assert_eq!(q1.placeholder.as_deref(), Some("Additional test notes"));
        assert_eq!(q1.options[0].label, "Unit & integration");
        assert!(q1.options[0].recommended);

        let q2 = &batch.questions[2];
        assert_eq!(q2.id, "release_date");
        assert!(q2.options.is_empty());
        assert!(q2.allow_other);
        assert_eq!(q2.placeholder.as_deref(), Some("YYYY-MM-DD"));
    }

    #[test]
    fn auto_decline_question_gate_fails_cleanly() {
        let gate = AutoDeclineQuestionGate::default();
        let batch = QuestionBatch {
            id: "b1".into(),
            title: None,
            intro: None,
            questions: vec![QuestionItem {
                id: "q1".into(),
                header: None,
                prompt: "Proceed?".into(),
                options: vec![],
                multi_select: false,
                allow_other: true,
                placeholder: None,
            }],
        };
        let err = gate.ask_blocking(batch).unwrap_err();
        assert!(err.contains("non-interactive"));
    }

    #[test]
    fn normalize_question_tool_args_dispatches_both_structured_and_html() {
        let html_args = json!({
            "i": "Pick mode",
            "html": "<form><fieldset><legend>Mode?</legend><label><input type=\"radio\" name=\"m\" value=\"fast\" checked>Fast</label></fieldset></form>"
        });
        let batch = normalize_question_tool_args(&html_args).expect("html via unified");
        assert_eq!(batch.title.as_deref(), Some("Pick mode"));
        assert_eq!(batch.questions.len(), 1);
        assert_eq!(batch.questions[0].options[0].id, "fast");
    }
}

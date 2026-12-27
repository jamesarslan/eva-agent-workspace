//! Values that stay in the memory of this program. A text gets a lock in their place
//! (`$$<KIND>_<8 signs>:L$$`), and only a command of this computer gets the value back.

use super::find::{find_secret_spans, lock_ranges, SecretSpan};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;

const MAX_VAULT_ENTRIES: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretsMode {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretsConfig {
    pub mode: SecretsMode,
    pub restore_in_tools: bool,
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self {
            mode: SecretsMode::Auto,
            restore_in_tools: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretDetection {
    pub placeholder: String,
    pub kind: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObfuscateResult {
    pub text: String,
    pub detections: Vec<SecretDetection>,
}

#[derive(Default)]
struct VaultInner {
    placeholder_to_raw: HashMap<String, String>,
    raw_to_placeholder: HashMap<String, (String, String)>,
    insertion_order: Vec<String>,
}

impl VaultInner {
    fn register(&mut self, raw: &str, kind: &str) -> String {
        if let Some((existing, _)) = self.raw_to_placeholder.get(raw) {
            return existing.clone();
        }
        // Stable in this vault only. Re-entering the same value after a
        // clear or restart must not reactivate an archived lock.
        let placeholder = loop {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let candidate = format!("$${kind}_{}:L$$", id[..8].to_ascii_uppercase());
            if !self.placeholder_to_raw.contains_key(&candidate) {
                break candidate;
            }
        };
        if self.placeholder_to_raw.len() >= MAX_VAULT_ENTRIES {
            if let Some(oldest) = self.insertion_order.first().cloned() {
                self.insertion_order.remove(0);
                if let Some(old_raw) = self.placeholder_to_raw.remove(&oldest) {
                    self.raw_to_placeholder.remove(&old_raw);
                }
            }
        }
        self.placeholder_to_raw
            .insert(placeholder.clone(), raw.to_string());
        self.raw_to_placeholder
            .insert(raw.to_string(), (placeholder.clone(), kind.to_string()));
        self.insertion_order.push(placeholder.clone());
        placeholder
    }
}

/// What the person chose about secrets, from wherever this program keeps it.
pub trait Chosen {
    fn secrets(&self) -> SecretsConfig;
}

impl Chosen for SecretsConfig {
    fn secrets(&self) -> SecretsConfig {
        self.clone()
    }
}

/// Strictly in-memory session vault mapping lock placeholders back to raw secrets.
#[derive(Default)]
pub struct SessionSecretVault {
    inner: Mutex<VaultInner>,
}

impl SessionSecretVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn count(&self) -> usize {
        self.inner.lock().map(|g| g.placeholder_to_raw.len()).unwrap_or(0)
    }

    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.placeholder_to_raw.clear();
            g.raw_to_placeholder.clear();
            g.insertion_order.clear();
        }
    }

    /// The broad check of memory, with locks in place of what it finds.
    pub fn obfuscate_text(&self, text: &str, scrub_known: bool) -> ObfuscateResult {
        self.lock_spans(text, find_secret_spans(text), scrub_known)
    }

    /// Put a lock in place of each span.
    fn lock_spans(&self, text: &str, spans: Vec<SecretSpan>, scrub_known: bool) -> ObfuscateResult {
        if text.is_empty() {
            return ObfuscateResult {
                text: String::new(),
                detections: Vec::new(),
            };
        }
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut detections = Vec::new();
        let mut out = if spans.is_empty() {
            text.to_string()
        } else {
            let mut buf = String::with_capacity(text.len());
            let mut cursor = 0usize;
            for sp in spans {
                if sp.start < cursor || sp.end > text.len() {
                    continue;
                }
                buf.push_str(&text[cursor..sp.start]);
                let raw = &text[sp.start..sp.end];
                let placeholder = guard.register(raw, sp.kind);
                buf.push_str(&placeholder);
                detections.push(SecretDetection {
                    placeholder,
                    kind: sp.kind.to_string(),
                    label: sp.label.to_string(),
                });
                cursor = sp.end;
            }
            buf.push_str(&text[cursor..]);
            buf
        };

        if scrub_known && !guard.raw_to_placeholder.is_empty() {
            // Longest raw values first so shorter substrings never tear longer tokens.
            let mut pairs: Vec<(String, String, String)> = guard
                .raw_to_placeholder
                .iter()
                .map(|(r, (p, k))| (r.clone(), p.clone(), k.clone()))
                .collect();
            pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
            for (raw, placeholder, kind) in pairs {
                if (raw.len() >= 6 || raw == out) && out.contains(&raw) {
                    out = out.replace(&raw, &placeholder);
                    if !detections.iter().any(|d| d.placeholder == placeholder) {
                        detections.push(SecretDetection {
                            placeholder,
                            kind,
                            label: "Known session secret redacted".to_string(),
                        });
                    }
                }
            }
        }

        ObfuscateResult {
            text: out,
            detections,
        }
    }

    /// Hide the secrets in a person's message when protection is on: those with a known form and
    /// those that only the words beside them give away.
    pub fn obfuscate_if_enabled(&self, chosen: &impl Chosen, text: &str) -> ObfuscateResult {
        let mode = chosen.secrets().mode;
        if mode == SecretsMode::Off {
            return ObfuscateResult { text: text.to_string(), detections: Vec::new() };
        }
        self.lock_spans(text, typed_spans(text), mode == SecretsMode::On)
    }

    /// The same for an attached file. A program is full of words like "key", so only values with a
    /// known form count there.
    pub fn obfuscate_file_if_enabled(&self, chosen: &impl Chosen, text: &str) -> String {
        match chosen.secrets().mode {
            SecretsMode::Off => text.to_string(),
            mode => self.lock_spans(text, super::spans(text), mode == SecretsMode::On).text,
        }
    }

    /// Keep one value the message box has already recognised, whatever it looks like.
    pub fn keep(&self, chosen: &impl Chosen, raw: &str, kind: &str) -> Option<SecretDetection> {
        let kind = if (2..=24).contains(&kind.len()) && kind.bytes().all(|c| c.is_ascii_uppercase() || c == b'_') { kind } else { "SECRET" };
        if raw.trim().is_empty() || chosen.secrets().mode == SecretsMode::Off {
            return None;
        }
        let placeholder = self.inner.lock().unwrap_or_else(|e| e.into_inner()).register(raw, kind);
        Some(SecretDetection { placeholder, kind: kind.to_string(), label: "Key in the message".into() })
    }

    /// The value behind a lock, while Eva still holds it. Only for the key store.
    pub fn value(&self, lock: &str) -> Option<String> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).placeholder_to_raw.get(lock).cloned()
    }

    pub fn current_locks(&self, user_text: &str) -> Vec<String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.placeholder_to_raw.keys()
            .filter(|lock| user_text.contains(lock.as_str()))
            .cloned()
            .collect()
    }

    pub fn restore_str(&self, text: &str, locks: &[String]) -> String {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = text.to_string();
        for lock in locks {
            if let Some(raw) = guard.placeholder_to_raw.get(lock) {
                out = out.replace(lock, raw);
            }
        }
        out
    }

    /// Redact output without ever turning an agent's own output into a
    /// restorable credential. Existing locks stay stable across tool echoes.
    pub fn scrub_output(&self, text: &str) -> String {
        let mut safe = text.to_owned();
        if let Ok(guard) = self.inner.lock() {
            let mut matching: Vec<_> = guard.raw_to_placeholder.iter()
                .filter(|(raw, _)| (raw.len() >= 6 || raw.as_str() == text) && text.contains(raw.as_str()))
                .collect();
            matching.sort_by_key(|(raw, _)| std::cmp::Reverse(raw.len()));
            for (raw, (placeholder, _)) in matching {
                safe = safe.replace(raw, placeholder);
            }
        }
        without_keys(&safe)
    }

    pub fn scrub_event(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.scrub_output(s),
            Value::Array(values) => values.iter_mut().for_each(|v| self.scrub_event(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.scrub_event(v)),
            _ => {}
        }
    }

    /// Memory needs the broad check: also a name beside a value counts.
    pub fn unsafe_for_memory(&self, text: &str) -> bool {
        text.contains(":L$$") || !find_secret_spans(text).is_empty() || self.scrub_output(text) != text
    }

    /// Takes out all that `unsafe_for_memory` finds, for a text that stays. Output keeps more: there
    /// a name beside an example value is no secret.
    pub fn scrub_for_memory(&self, text: &str) -> String {
        let mut safe = self.scrub_output(text);
        for span in find_secret_spans(&safe).into_iter().rev() {
            safe.replace_range(span.start..span.end, "[REDACTED]");
        }
        safe
    }

    /// How many bytes the longest value has that Eva hides.
    pub fn longest(&self) -> usize {
        self.inner.lock().map_or(usize::MAX, |inner| inner.raw_to_placeholder.keys().map(String::len).max().unwrap_or(0))
    }

    /// Whether a value that Eva hides stands in this text.
    pub fn holds_value(&self, text: &str) -> bool {
        self.inner.lock().is_ok_and(|inner| {
            inner.raw_to_placeholder.keys().any(|raw| (raw.len() >= 6 || raw == text) && text.contains(raw.as_str()))
        })
    }
}

/// A name or a preview has no use for a lock.
pub fn without_locks(text: &str) -> String {
    let mut out = text.to_owned();
    for (start, end) in lock_ranges(text).into_iter().rev() {
        out.replace_range(start..end, "(hidden key)");
    }
    out
}

/// Everything in a person's message that is a secret, in order.
fn typed_spans(text: &str) -> Vec<SecretSpan> {
    let mut spans = find_secret_spans(text);
    let taken: Vec<_> = spans.iter().map(|s| (s.start, s.end)).chain(lock_ranges(text)).collect();
    spans.extend(super::typed_keys(text, &taken));
    spans.sort_by_key(|span| span.start);
    spans
}

/// Words of a program that a person or a model gets to see, without anything that looks like a key.
pub fn without_keys(text: &str) -> String {
    let mut safe = text.to_owned();
    // A command can still read them from the start of the program that runs it.
    for value in eva_harness::own_key_values() {
        safe = safe.replace(&value, "[REDACTED]");
    }
    // Replace from the end so earlier byte offsets remain valid.
    for span in super::spans(&safe).into_iter().rev() {
        safe.replace_range(span.start..span.end, "[REDACTED]");
    }
    safe
}


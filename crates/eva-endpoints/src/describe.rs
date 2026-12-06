//! Endpoint description, harness compatibility, and user-facing warnings.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::kinds::{find_kind, ProtocolKind, HARNESSES};
use crate::probe::{AuthState, EndpointRecord, ModelInfo, Protocols};

/// Compatibility status for one agent harness against a probed endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessCompat {
    pub ok: bool,
    pub reason: String,
}

/// Enriched probe result returned by [`describe`], [`probe`], and [`scan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DescribedEndpoint {
    pub base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub kind: String,
    pub label: String,
    pub auth: AuthState,
    pub models: Vec<ModelInfo>,
    pub protocols: Protocols,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_system: Option<bool>,
    pub compat: BTreeMap<String, HarnessCompat>,
    pub warnings: Vec<String>,
    /// Always empty in this crate (saved connections are out of scope).
    pub connection_id: String,
}

fn format_commas(n: u64) -> String {
    let s = n.to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

fn join_or(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_string(),
        [head @ .., last] => format!("{} or {}", head.join(", "), last),
    }
}

fn protocol_flag(protocols: Protocols, kind: ProtocolKind) -> Option<bool> {
    match kind {
        ProtocolKind::Chat => protocols.chat,
        ProtocolKind::Responses => protocols.responses,
        ProtocolKind::Messages => protocols.messages,
    }
}

/// Compute harness compatibility for an attached endpoint.
pub fn compat(
    subject: &str,
    protocols: Protocols,
    late_system: Option<bool>,
) -> BTreeMap<String, HarnessCompat> {
    let late = late_system == Some(false);
    let mut usable: Vec<&str> = HARNESSES
        .iter()
        .filter(|h| !h.native_only && protocol_flag(protocols, h.protocol) != Some(false))
        .map(|h| h.id)
        .collect();
    if late {
        usable.retain(|name| {
            HARNESSES
                .iter()
                .find(|h| h.id == *name)
                .and_then(|h| h.late_message)
                .is_none()
        });
    }

    let mut out = BTreeMap::new();
    for h in HARNESSES {
        let api = h.protocol.label();
        let offered = protocol_flag(protocols, h.protocol);
        let (mut ok, mut reason) = (true, String::new());

        if offered == Some(true) && !h.native_only {
            // Supported and confirmed
        } else if h.native_only {
            ok = false;
            reason = format!(
                "{} signs in with its own account; choose Agent account as the source to use it.",
                h.id
            );
        } else if offered == Some(false) {
            ok = false;
            let others = if usable.is_empty() {
                "another source".to_string()
            } else {
                format!("{}, or another source", join_or(&usable))
            };
            reason = format!(
                "{} needs the {} API, which {} does not offer; choose {}.",
                h.id, api, subject, others
            );
        } else {
            reason = format!(
                "{} is not confirmed to offer the {} API, so {} may fail to connect.",
                subject, api, h.id
            );
        }

        if ok && late {
            if let Some(late_msg) = h.late_message {
                ok = false;
                let others = if usable.is_empty() {
                    "choose another source".to_string()
                } else {
                    format!("use {}", join_or(&usable))
                };
                reason = format!(
                    "This server's chat template rejects the {} {} sends mid-conversation. Serve the model with Workbench, which fixes the template, or {}.",
                    late_msg, h.id, others
                );
            }
        }

        out.insert(h.id.to_string(), HarnessCompat { ok, reason });
    }
    out
}

fn chosen_model<'a>(models: &'a [ModelInfo], model: &str) -> Option<(String, Option<u64>)> {
    if !model.is_empty() {
        return match models.iter().find(|m| m.id == model) {
            Some(m) => Some((m.id.clone(), m.context)),
            None => Some((model.to_string(), None)),
        };
    }
    let loaded: Vec<&ModelInfo> = models.iter().filter(|m| m.loaded == Some(true)).collect();
    if loaded.len() == 1 {
        Some((loaded[0].id.clone(), loaded[0].context))
    } else {
        None
    }
}

/// Build user-facing warnings for a probed endpoint and optional selected model.
pub fn warnings(record: &EndpointRecord, model: &str, assumed: bool) -> Vec<String> {
    let kind_spec = find_kind(&record.kind);
    let label = kind_spec
        .map(|k| k.label)
        .unwrap_or("OpenAI-compatible server");
    let exposed = kind_spec.is_some_and(|k| k.exposed);

    let mut notes = Vec::new();
    if record.auth == AuthState::Required {
        notes.push(format!(
            "{label} needs its API key before models can be listed."
        ));
    }
    if exposed && record.auth == AuthState::None {
        notes.push(format!(
            "{label} listens on every network interface by default and answered without a key; bind it to 127.0.0.1 or set a key if other devices share your network."
        ));
    }
    if matches!(record.auth, AuthState::Required | AuthState::Rejected) {
        return notes;
    }

    if let Some((ident, size)) = chosen_model(&record.models, model) {
        if let Some(ctx) = size {
            if ctx < 16_000 {
                notes.push(format!(
                    "{ident} is loaded with a {}-token context, which is small for an agent; raise the context size in {label} and check again.",
                    format_commas(ctx)
                ));
            }
        } else if assumed {
            notes.push(format!(
                "{label} did not report a context size for {ident}, so 32,768 tokens is assumed; set the context size on the connection if the server uses another value."
            ));
        }
    }

    notes
}

/// Enrich a raw [`EndpointRecord`] with its human label, harness compatibility, and warnings.
pub fn describe(record: &EndpointRecord, model: &str) -> DescribedEndpoint {
    let label = find_kind(&record.kind)
        .map(|k| k.label)
        .unwrap_or("OpenAI-compatible server")
        .to_string();
    let compat_map = compat(&label, record.protocols, record.late_system);
    let warning_list = warnings(record, model, true);
    DescribedEndpoint {
        base: record.base.clone(),
        port: record.port,
        kind: record.kind.clone(),
        label,
        auth: record.auth,
        models: record.models.clone(),
        protocols: record.protocols,
        late_system: record.late_system,
        compat: compat_map,
        warnings: warning_list,
        connection_id: String::new(),
    }
}

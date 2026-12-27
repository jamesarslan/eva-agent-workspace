//! Find and check model servers that are already running. Loopback or a typed address only.
#![forbid(unsafe_code)]

pub mod address;
pub mod describe;
pub mod facts;
pub mod http;
pub mod keys;
pub mod kinds;
pub mod probe;
pub mod proxy;
pub mod thinking;
pub mod tool_calls;

pub use address::{auth_headers, is_canonical_openrouter, is_loopback, normalise_address, EndpointError};
pub use describe::{compat, describe, warnings, DescribedEndpoint, HarnessCompat};
pub use facts::{ask_facts, ask_facts_with, ask_pictures, ask_pictures_with, is_dated, list_request, lists_without_key, read_facts, ModelFacts};
pub use http::{HttpResponse, Transport, UreqTransport, MAX_BODY_BYTES};
pub use keys::{can_chat, can_offer_nitro, check_key, check_key_with, nitro_base, KeyTrouble, NITRO_SUFFIX};
pub use kinds::{
    find_kind, hint_text, ContextSource, HarnessSpec, IdentityMarks, IdentityMatch, IdentityRule,
    ProtocolKind, ServerKind, HARNESSES, HINT_LMSTUDIO_SERVER_OFF, HINT_LMSTUDIO_SERVER_OFF_TEXT,
    IDENTITY_RULES, KINDS, LMSTUDIO_CONTROL_PORTS, SWEEP_PORTS,
};
pub use probe::{
    late_system, late_system_with, listed, loaded_model, loaded_model_with, loaded_window_with_key, model_context,
    model_context_with, parse_json, probe,
    probe_base, probe_protocols, probe_protocols_raw, probe_protocols_with, probe_with, scan,
    scan_with, sweep_with, AuthState, EndpointRecord, Hint, ListedModel, LoadedModel, ModelInfo,
    Protocols, ScanResult, SweepResult, LATE_TIMEOUT, LISTEN_TIMEOUT, MODEL_CONTEXT_TIMEOUT, PROBE_TIMEOUT,
    SWEEP_TIMEOUT,
};
pub use thinking::Thinking;
pub use tool_calls::ToolTrouble;

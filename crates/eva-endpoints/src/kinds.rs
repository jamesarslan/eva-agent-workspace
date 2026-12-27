//! Static server-kind, identity-probe, port, harness, and hint tables.

use serde::{Deserialize, Serialize};

/// Default loopback ports swept by `scan` (includes `eva_engines::DEFAULT_SERVE_PORT`, 10532).
pub const SWEEP_PORTS: &[u16] = &[
    10532, 11434, 1234, 9931, 8080, 8081, 8000, 1337, 5001, 5000, 13305, 30000, 10240, 10540,
    10549, 9292, 8095,
];

/// LM Studio control ports checked when no LM Studio API server was found.
pub const LMSTUDIO_CONTROL_PORTS: &[u16] = &[41343, 52993, 16141, 39414, 22931];

/// Hint ID emitted when LM Studio is running with its local server disabled.
pub const HINT_LMSTUDIO_SERVER_OFF: &str = "lmstudio-server-off";

/// User-facing hint text for `HINT_LMSTUDIO_SERVER_OFF`.
pub const HINT_LMSTUDIO_SERVER_OFF_TEXT: &str =
    "LM Studio is running, but its local server is off. In LM Studio open Developer and start the server, then scan again.";

/// Where a server kind reports model context windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextSource {
    Ollama,
    LmStudio,
    Props,
    Kobold,
    Item,
    None,
}

/// Passive identity markers checked against `/models` headers and items.
#[derive(Debug, Clone, Copy)]
pub struct IdentityMarks {
    pub server: &'static [&'static str],
    pub owned_by: &'static [&'static str],
    pub realm: &'static [&'static str],
}

impl IdentityMarks {
    pub const EMPTY: Self = Self {
        server: &[],
        owned_by: &[],
        realm: &[],
    };
}

/// Specification for one known local/compatible model server kind.
#[derive(Debug, Clone, Copy)]
pub struct ServerKind {
    pub id: &'static str,
    pub label: &'static str,
    pub context_source: ContextSource,
    pub anthropic_prefix: &'static str,
    pub identity: IdentityMarks,
    pub exposed: bool,
}

/// All known server kinds, in reference matching order.
pub const KINDS: &[ServerKind] = &[
    ServerKind {
        id: "ollama",
        label: "Ollama",
        context_source: ContextSource::Ollama,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: false,
    },
    ServerKind {
        id: "lmstudio",
        label: "LM Studio",
        context_source: ContextSource::LmStudio,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: false,
    },
    ServerKind {
        id: "llamacpp",
        label: "llama.cpp server",
        context_source: ContextSource::Props,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &["llama.cpp"],
            owned_by: &["llamacpp"],
            realm: &[],
        },
        exposed: false,
    },
    ServerKind {
        id: "vllm",
        label: "vLLM",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &[],
            owned_by: &["vllm"],
            realm: &[],
        },
        exposed: true,
    },
    ServerKind {
        id: "mlx-lm",
        label: "MLX LM server",
        context_source: ContextSource::None,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: false,
    },
    ServerKind {
        id: "mlx-omni",
        label: "MLX Omni Server",
        context_source: ContextSource::None,
        anthropic_prefix: "/anthropic",
        identity: IdentityMarks::EMPTY,
        exposed: true,
    },
    ServerKind {
        id: "jan",
        label: "Jan",
        context_source: ContextSource::None,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: false,
    },
    ServerKind {
        id: "koboldcpp",
        label: "KoboldCpp",
        context_source: ContextSource::Kobold,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &["koboldcppserver"],
            owned_by: &["koboldcpp"],
            realm: &[],
        },
        exposed: true,
    },
    ServerKind {
        id: "textgen",
        label: "text-generation-webui",
        context_source: ContextSource::None,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &[],
            owned_by: &["user"],
            realm: &[],
        },
        exposed: false,
    },
    ServerKind {
        id: "localai",
        label: "LocalAI",
        context_source: ContextSource::None,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: true,
    },
    ServerKind {
        id: "llama-swap",
        label: "llama-swap",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &[],
            owned_by: &["llama-swap"],
            realm: &["llama-swap"],
        },
        exposed: true,
    },
    ServerKind {
        id: "tabbyapi",
        label: "TabbyAPI",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &[],
            owned_by: &["tabbyAPI"],
            realm: &[],
        },
        exposed: false,
    },
    ServerKind {
        id: "sglang",
        label: "SGLang",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &[],
            owned_by: &["sglang"],
            realm: &[],
        },
        exposed: false,
    },
    ServerKind {
        id: "lemonade",
        label: "Lemonade Server",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks {
            server: &[],
            owned_by: &["lemonade"],
            realm: &[],
        },
        exposed: false,
    },
    ServerKind {
        id: "strata",
        label: "Strata",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: false,
    },
    ServerKind {
        id: "generic",
        label: "OpenAI-compatible server",
        context_source: ContextSource::Item,
        anthropic_prefix: "",
        identity: IdentityMarks::EMPTY,
        exposed: false,
    },
];

/// Look up a server kind by its identifier.
pub fn find_kind(id: &str) -> Option<&'static ServerKind> {
    KINDS.iter().find(|k| k.id == id)
}

/// Active identity probe matcher.
#[derive(Debug, Clone, Copy)]
pub enum IdentityMatch {
    /// JSON value at `keys` equals string `want`.
    EqStr(&'static [&'static str], &'static str),
    /// JSON value at `keys` equals bool `want`.
    EqBool(&'static [&'static str], bool),
    /// JSON object contains all `keys`.
    Has(&'static [&'static str]),
    /// Response body text contains substring.
    Text(&'static str),
    /// Trimmed response body text equals string.
    TextIs(&'static str),
    /// Lowercased `server` response header contains substring.
    Server(&'static str),
}

/// One active identity probe rule.
#[derive(Debug, Clone, Copy)]
pub struct IdentityRule {
    pub kind: &'static str,
    pub path: &'static str,
    pub matcher: IdentityMatch,
}

/// Active identity probe rules, in exact reference order.
pub const IDENTITY_RULES: &[IdentityRule] = &[
    IdentityRule {
        kind: "strata",
        path: "/health",
        matcher: IdentityMatch::EqStr(&["service"], "strata"),
    },
    IdentityRule {
        kind: "koboldcpp",
        path: "/api/extra/version",
        matcher: IdentityMatch::EqStr(&["result"], "KoboldCpp"),
    },
    IdentityRule {
        kind: "localai",
        path: "/.well-known/localai.json",
        matcher: IdentityMatch::Has(&["endpoints", "version"]),
    },
    IdentityRule {
        kind: "tabbyapi",
        path: "/.well-known/serviceinfo",
        matcher: IdentityMatch::EqStr(&["software", "name"], "TabbyAPI"),
    },
    IdentityRule {
        kind: "lmstudio",
        path: "/lmstudio-greeting",
        matcher: IdentityMatch::EqBool(&["lmstudio"], true),
    },
    IdentityRule {
        kind: "lemonade",
        path: "/v1/health",
        matcher: IdentityMatch::Has(&["all_models_loaded"]),
    },
    IdentityRule {
        kind: "sglang",
        path: "/",
        matcher: IdentityMatch::Text("SGLang is running"),
    },
    IdentityRule {
        kind: "ollama",
        path: "/",
        matcher: IdentityMatch::Text("Ollama is running"),
    },
    IdentityRule {
        kind: "llamacpp",
        path: "/health",
        matcher: IdentityMatch::Server("llama.cpp"),
    },
    IdentityRule {
        kind: "llama-swap",
        path: "/health",
        matcher: IdentityMatch::TextIs("OK"),
    },
    IdentityRule {
        kind: "vllm",
        path: "/version",
        matcher: IdentityMatch::Has(&["version"]),
    },
    IdentityRule {
        kind: "jan",
        path: "/openapi.json",
        matcher: IdentityMatch::EqStr(&["info", "title"], "Jan API Server Endpoints"),
    },
    IdentityRule {
        kind: "mlx-omni",
        path: "/openapi.json",
        matcher: IdentityMatch::EqStr(&["info", "title"], "MLX Omni Server"),
    },
];

/// Protocol required by an agent harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProtocolKind {
    Chat,
    Responses,
    Messages,
}

impl ProtocolKind {
    pub fn label(self) -> &'static str {
        match self {
            ProtocolKind::Chat => "OpenAI Chat Completions",
            ProtocolKind::Responses => "OpenAI Responses",
            ProtocolKind::Messages => "Anthropic Messages",
        }
    }
}

/// Agent harness compatibility metadata.
#[derive(Debug, Clone, Copy)]
pub struct HarnessSpec {
    pub id: &'static str,
    pub protocol: ProtocolKind,
    pub native_only: bool,
    pub late_message: Option<&'static str>,
}

/// Harnesses checked by `compat` / `describe`.
pub const HARNESSES: &[HarnessSpec] = &[
    HarnessSpec {
        id: "OMP",
        protocol: ProtocolKind::Chat,
        native_only: false,
        late_message: None,
    },
    HarnessSpec {
        id: "Pi",
        protocol: ProtocolKind::Chat,
        native_only: false,
        late_message: None,
    },
    HarnessSpec {
        id: "Claude Code",
        protocol: ProtocolKind::Messages,
        native_only: false,
        late_message: Some("system message"),
    },
    HarnessSpec {
        id: "Codex",
        protocol: ProtocolKind::Responses,
        native_only: false,
        late_message: Some("developer message"),
    },
    HarnessSpec {
        id: "Hermes",
        protocol: ProtocolKind::Chat,
        native_only: true,
        late_message: None,
    },
    HarnessSpec {
        id: "opencode",
        protocol: ProtocolKind::Chat,
        native_only: false,
        late_message: None,
    },
];

/// Look up user-facing hint text by hint ID.
pub fn hint_text(id: &str) -> Option<&'static str> {
    match id {
        HINT_LMSTUDIO_SERVER_OFF => Some(HINT_LMSTUDIO_SERVER_OFF_TEXT),
        _ => None,
    }
}

//! The vendor coding programs Eva can talk to in folder chat and in the daemon.

use eva_acp::{Modes, Program as AcpProgram};
use serde::{Deserialize, Serialize};

/// One vendor coding program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Antigravity,
    Acp(AcpProgram),
}

/// One model a program offers, with optional effort levels and context room.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProgramModel {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resolved: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub efforts: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub default_effort: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
}

const AGY_ASKS: Modes = Modes {
    wanted: &["default", "ask", "agent"],
    must: false,
    unasked: &["accept-edits", "auto", "yolo", "bypassPermissions", "dangerously-skip-permissions"],
};

const AGY_LOOKS: Modes = Modes {
    wanted: &["plan"],
    must: true,
    unasked: &["accept-edits", "auto", "yolo", "bypassPermissions", "dangerously-skip-permissions"],
};

impl Agent {
    pub const ALL: [Self; 10] = [
        Self::Claude,
        Self::Antigravity,
        Self::Acp(AcpProgram::Copilot),
        Self::Acp(AcpProgram::Grok),
        Self::Acp(AcpProgram::Cursor),
        Self::Acp(AcpProgram::Kimi),
        Self::Acp(AcpProgram::Qwen),
        Self::Acp(AcpProgram::OpenCode),
        Self::Acp(AcpProgram::Goose),
        Self::Acp(AcpProgram::Gemini),
    ];

    pub fn parse(raw: &str) -> Option<Self> {
        let id = raw.trim().to_ascii_lowercase();
        match id.as_str() {
            "claude" | "claude-code" => Some(Self::Claude),
            "agy" | "antigravity" => Some(Self::Antigravity),
            "gemini-cli" => Some(Self::Acp(AcpProgram::Gemini)),
            "kimi-code" => Some(Self::Acp(AcpProgram::Kimi)),
            "qwen-code" => Some(Self::Acp(AcpProgram::Qwen)),
            "cursor-agent" => Some(Self::Acp(AcpProgram::Cursor)),
            other => AcpProgram::parse(other).map(Self::Acp),
        }
    }

    /// Canonical identifier stored in settings, sessions, and caches.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "agy",
            Self::Acp(program) => program.id(),
        }
    }

    /// Plain display name for a person.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Antigravity => "Antigravity",
            Self::Acp(program) => program.label(),
        }
    }

    /// Executable name looked up on `PATH`.
    pub const fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "agy",
            Self::Acp(program) => program.binary(),
        }
    }

    /// The vendor's own login command shown when nobody is signed in.
    pub const fn login(self) -> &'static str {
        match self {
            Self::Claude => "claude auth login",
            Self::Antigravity => "agy login",
            Self::Acp(program) => program.login(),
        }
    }

    /// Installation docs page shown when the binary is missing.
    pub const fn install_page(self) -> &'static str {
        match self {
            Self::Claude => "https://code.claude.com/docs/en/setup",
            Self::Antigravity => "https://antigravity.google/docs/cli",
            Self::Acp(program) => program.install().page,
        }
    }

    /// Whether to record reported costs as plan worth.
    pub const fn in_plan(self) -> bool {
        match self {
            Self::Claude
            | Self::Antigravity
            | Self::Acp(
                AcpProgram::Copilot | AcpProgram::Grok | AcpProgram::Cursor | AcpProgram::Kimi,
            ) => true,
            Self::Acp(
                AcpProgram::Qwen | AcpProgram::OpenCode | AcpProgram::Goose | AcpProgram::Gemini,
            ) => false,
        }
    }

    /// Short price label in `/model`.
    pub const fn price(self) -> &'static str {
        if self.in_plan() { "your plan" } else { "your account" }
    }

    /// Search words matched by `/model <query>`.
    pub const fn aliases(self) -> &'static str {
        match self {
            Self::Claude => "claude claude-code anthropic",
            Self::Antigravity => "antigravity agy google",
            Self::Acp(AcpProgram::Copilot) => "copilot github",
            Self::Acp(AcpProgram::Grok) => "grok xai",
            Self::Acp(AcpProgram::Cursor) => "cursor cursor-agent",
            Self::Acp(AcpProgram::Kimi) => "kimi kimi-code moonshot",
            Self::Acp(AcpProgram::Qwen) => "qwen qwen-code alibaba",
            Self::Acp(AcpProgram::OpenCode) => "opencode",
            Self::Acp(AcpProgram::Goose) => "goose",
            Self::Acp(AcpProgram::Gemini) => "gemini gemini-cli google",
        }
    }

    /// ACP startup arguments when driven over ACP (`Antigravity` and all `Acp` agents).
    pub const fn acp_start(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &[],
            Self::Antigravity => &["acp"],
            Self::Acp(program) => program.start(),
        }
    }

    /// Extra env vars for ACP startup (never weakens permissions).
    pub const fn acp_env(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Claude | Self::Antigravity => &[],
            Self::Acp(program) => program.env(),
        }
    }

    /// Env vars that disable project-brought hooks/plugins when a folder is not yet trusted.
    pub const fn without_folder(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Claude | Self::Antigravity => &[],
            Self::Acp(program) => program.without_folder(),
        }
    }

    /// ACP mode rules for normal turns (asking before changes).
    pub const fn asks(self) -> Modes {
        match self {
            Self::Antigravity => AGY_ASKS,
            Self::Acp(program) => program.asks(),
            Self::Claude => Modes { wanted: &[], must: false, unasked: &[] },
        }
    }

    /// ACP mode rules for read-only / "Plans only" turns. `None` when the agent has no read-only mode.
    pub fn looks(self) -> Option<Modes> {
        match self {
            Self::Antigravity => Some(AGY_LOOKS),
            Self::Acp(program) => program.looks(),
            Self::Claude => None,
        }
    }

    /// Whether this program speaks ACP over stdio.
    pub const fn uses_acp(self) -> bool {
        !matches!(self, Self::Claude)
    }

    /// Whether this program's models are known to accept thinking effort levels.
    pub const fn supports_effort(self) -> bool {
        matches!(self, Self::Claude | Self::Antigravity)
    }

    /// Optional one-line note shown once per chat explaining a program's permission boundaries.
    pub fn permission_note(self, _strict_reads: bool) -> Option<&'static str> {
        match self {
            Self::Claude => Some(
                "Claude Code reads files, and runs what you allowed in its own settings, without asking here. Everything else asks here.",
            ),
            _ => None,
        }
    }
}

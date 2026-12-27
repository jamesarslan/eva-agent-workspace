//! The agents that speak the protocol, each as a few facts. The facts come from the vendors' own
//! pages and from starting the programs, in December 2026.
use crate::Modes;

/// One agent. Its name in Eva is its place in this list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Program { Copilot, Grok, Cursor, Kimi, Qwen, OpenCode, Goose, Gemini }

/// How a person gets it. `/login` offers to run this command after one yes; Eva never runs it unasked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Install {
    pub page: &'static str,
    pub unix: &'static str,
    pub windows: &'static str,
}

struct Row {
    id: &'static str,
    label: &'static str,
    binary: &'static str,
    /// The words that start it as an agent on standard input and output.
    start: &'static [&'static str],
    env: &'static [(&'static str, &'static str)],
    /// The vendor's setting for one start with which it leaves out the programs, servers and
    /// permissions that a folder brings. Empty when there is none.
    without_folder: &'static [(&'static str, &'static str)],
    install: Install,
    /// The vendor's own commands. A person runs them, or `/login` opens them in the terminal; Eva never reads the sign-in.
    login: &'static str,
    logout: &'static str,
    /// Whose accounts may answer this way, in a sentence.
    accounts: &'static str,
    asks: Modes,
    looks: Modes,
    /// It reported a whole turn to Eva with an account of a person. Until then the pages say so.
    tried: bool,
}

const COPILOT: Row = Row {
    id: "copilot",
    label: "GitHub Copilot",
    binary: "copilot",
    start: &["--acp"],
    env: &[],
    without_folder: &[],
    install: Install {
        page: "https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli",
        unix: "curl -fsSL https://gh.io/copilot-install | bash",
        windows: "winget install GitHub.Copilot",
    },
    login: "copilot login",
    logout: "copilot, then /logout",
    accounts: "A GitHub Copilot plan.",
    asks: Modes { wanted: &["agent"], must: false, unasked: &["autopilot"] },
    looks: Modes { wanted: &["plan"], must: true, unasked: &["autopilot"] },
    tried: false,
};

const GROK: Row = Row {
    id: "grok",
    label: "Grok Build",
    binary: "grok",
    start: &["agent", "stdio"],
    env: &[],
    without_folder: &[],
    install: Install {
        page: "https://docs.grok.com/build/overview",
        unix: "curl -fsSL https://x.ai/cli/unified/install.sh | bash",
        windows: "irm https://x.ai/cli/unified/install.ps1 | iex",
    },
    login: "grok login",
    logout: "grok logout",
    accounts: "A Grok plan, or an xAI key in XAI_API_KEY.",
    asks: Modes { wanted: &["default"], must: false, unasked: &["auto", "yolo", "bypassPermissions", "acceptEdits"] },
    looks: Modes { wanted: &["plan"], must: true, unasked: &["auto", "yolo", "bypassPermissions", "acceptEdits"] },
    tried: false,
};

const CURSOR: Row = Row {
    id: "cursor",
    label: "Cursor",
    binary: "cursor-agent",
    start: &["acp"],
    env: &[],
    without_folder: &[],
    install: Install {
        page: "https://cursor.com/docs/cli/acp",
        unix: "curl https://cursor.com/install -fsS | bash",
        windows: "irm 'https://cursor.com/install?win32=true' | iex",
    },
    login: "cursor-agent login",
    logout: "cursor-agent logout",
    accounts: "A paid Cursor plan.",
    asks: Modes { wanted: &["agent"], must: false, unasked: &["yolo", "auto-run"] },
    looks: Modes { wanted: &["plan", "ask"], must: true, unasked: &["yolo", "auto-run"] },
    tried: false,
};

const KIMI: Row = Row {
    id: "kimi",
    label: "Kimi Code",
    binary: "kimi",
    start: &["acp"],
    env: &[],
    without_folder: &[],
    install: Install {
        page: "https://www.kimi.com/code/docs/en/kimi-code-cli/guides/getting-started.html",
        unix: "curl -fsSL https://code.kimi.ai/kimi-code/install.sh | bash",
        windows: "irm https://code.kimi.ai/kimi-code/install.ps1 | iex",
    },
    login: "kimi login",
    logout: "kimi, then /logout",
    accounts: "A Kimi plan for your own interactive use, or a key that you set up in Kimi Code.",
    asks: Modes { wanted: &["default"], must: false, unasked: &["auto", "yolo"] },
    looks: Modes { wanted: &["plan"], must: true, unasked: &["auto", "yolo"] },
    tried: false,
};

const QWEN: Row = Row {
    id: "qwen",
    label: "Qwen Code",
    binary: "qwen",
    start: &["--acp"],
    env: &[],
    without_folder: &[("QWEN_CODE_SAFE_MODE", "1")],
    install: Install {
        page: "https://qwenlm.github.io/qwen-code-docs/en/users/quickstart/",
        unix: "npm install -g @qwen-code/qwen-code@latest",
        windows: "npm install -g @qwen-code/qwen-code@latest",
    },
    login: "qwen, then /auth",
    logout: "qwen, then /logout",
    accounts: "A key that you set up in Qwen Code. Whether a Qwen plan may answer here is not clear, so ask Qwen first.",
    // By itself it starts in a way that decides many steps alone.
    asks: Modes { wanted: &["default"], must: true, unasked: &["auto-edit", "auto", "yolo"] },
    looks: Modes { wanted: &["plan"], must: true, unasked: &["auto-edit", "auto", "yolo"] },
    tried: false,
};

const OPENCODE: Row = Row {
    id: "opencode",
    label: "OpenCode",
    binary: "opencode",
    start: &["acp"],
    // By itself it asks before no change and no command. Its own settings can make it ask.
    env: &[("OPENCODE_CONFIG_CONTENT", r#"{"permission":{"edit":"ask","bash":"ask","webfetch":"ask","external_directory":"ask"}}"#)],
    // Its settings leave out what the settings file of a folder names, but 1.19.6 still ran the
    // plugins in `.opencode/plugin` (tried on 26 December 2026).
    without_folder: &[],
    install: Install {
        page: "https://opencode.ai/docs/",
        unix: "curl -fsSL https://opencode.ai/v2/install | bash",
        windows: "npm install -g @opencode/cli",
    },
    login: "opencode auth login",
    logout: "opencode auth logout",
    accounts: "Any provider that you set up in OpenCode.",
    asks: Modes { wanted: &["build"], must: false, unasked: &[] },
    looks: Modes { wanted: &["plan"], must: true, unasked: &[] },
    tried: false,
};

const GOOSE: Row = Row {
    id: "goose",
    label: "Goose",
    binary: "goose",
    start: &["acp"],
    env: &[],
    without_folder: &[],
    install: Install {
        page: "https://goose-docs.ai/docs/getting-started/installation",
        unix: "curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash",
        windows: "https://goose-docs.ai/docs/getting-started/installation",
    },
    login: "goose configure",
    logout: "goose configure",
    accounts: "Any provider that you set up in Goose.",
    // By itself it asks about nothing.
    asks: Modes { wanted: &["approve"], must: true, unasked: &["auto", "smart_approve"] },
    // It has no way of working that only looks.
    looks: Modes { wanted: &[], must: true, unasked: &["auto", "smart_approve"] },
    tried: false,
};

const GEMINI: Row = Row {
    id: "gemini",
    label: "Gemini CLI",
    binary: "gemini",
    start: &["--acp"],
    env: &[],
    without_folder: &[("GEMINI_CLI_TRUST_WORKSPACE", "false")],
    install: Install {
        page: "https://geminicli.com/docs/get-started/installation/",
        unix: "npm install -g @google/gemini-cli",
        windows: "npm install -g @google/gemini-cli",
    },
    login: "gemini, then /auth",
    logout: "gemini, then /auth",
    accounts: "A Gemini key, Vertex AI, or Gemini Code Assist Standard or Enterprise. A Google AI plan works only through Antigravity.",
    asks: Modes { wanted: &["default"], must: false, unasked: &["autoEdit", "yolo"] },
    looks: Modes { wanted: &["plan"], must: true, unasked: &["autoEdit", "yolo"] },
    tried: false,
};

impl Program {
    pub const ALL: [Self; 8] = [Self::Copilot, Self::Grok, Self::Cursor, Self::Kimi, Self::Qwen, Self::OpenCode, Self::Goose, Self::Gemini];

    const fn row(self) -> &'static Row {
        match self {
            Self::Copilot => &COPILOT,
            Self::Grok => &GROK,
            Self::Cursor => &CURSOR,
            Self::Kimi => &KIMI,
            Self::Qwen => &QWEN,
            Self::OpenCode => &OPENCODE,
            Self::Goose => &GOOSE,
            Self::Gemini => &GEMINI,
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        let id = id.trim();
        Self::ALL.into_iter().find(|program| program.id().eq_ignore_ascii_case(id))
    }

    /// The name in settings, addresses and saved sessions.
    pub const fn id(self) -> &'static str { self.row().id }
    /// The name a person knows it by.
    pub const fn label(self) -> &'static str { self.row().label }
    /// The file that is looked for.
    pub const fn binary(self) -> &'static str { self.row().binary }
    pub const fn start(self) -> &'static [&'static str] { self.row().start }
    /// Settings for this one start. They only make the program ask more.
    pub const fn env(self) -> &'static [(&'static str, &'static str)] { self.row().env }
    /// For a folder that the person did not say yes to.
    pub const fn without_folder(self) -> &'static [(&'static str, &'static str)] { self.row().without_folder }
    pub const fn install(self) -> Install { self.row().install }
    pub const fn login(self) -> &'static str { self.row().login }
    pub const fn logout(self) -> &'static str { self.row().logout }
    pub const fn accounts(self) -> &'static str { self.row().accounts }
    pub const fn tried_with_an_account(self) -> bool { self.row().tried }
    /// The way of working in which it asks before a change or a command.
    pub const fn asks(self) -> Modes { self.row().asks }
    /// The way in which it only reads and plans. `None` when it has no such way.
    pub fn looks(self) -> Option<Modes> { Some(self.row().looks).filter(|modes| !modes.wanted.is_empty()) }
}

/// Commands of the agents' own chats that end their questions. A message to an agent can carry one,
/// and Eva does not pass it on.
pub fn skips_questions(message: &str) -> bool {
    const THEM: [&str; 10] = ["/always-approve", "/yolo", "/allow-all", "/allow-all-tools", "/auto", "/autopilot", "/permissions", "/approval-mode", "/mode", "/approve"];
    let first = message.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
    THEM.contains(&first.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_agent_starts_with_a_switch_that_ends_its_questions() {
        for program in Program::ALL {
            let words = [program.start().join(" "), program.env().iter().chain(program.without_folder()).map(|(name, value)| format!("{name}={value}")).collect::<Vec<_>>().join(" ")].concat().to_ascii_lowercase();
            for bad in ["yolo", "\":\"allow", "--allow", "allow_all", "skip", "bypass", "auto", "trust=1", "trust_workspace=true", "approve", "danger"] {
                assert!(!words.contains(bad), "{} starts with {bad}", program.id());
            }
            for modes in [Some(program.asks()), program.looks()].into_iter().flatten() {
                assert!(modes.wanted.iter().all(|mode| !modes.unasked.contains(mode)));
            }
        }
    }

    #[test]
    fn every_agent_has_its_facts() {
        for program in Program::ALL {
            assert_eq!(Program::parse(&program.id().to_ascii_uppercase()), Some(program));
            assert!(program.install().page.starts_with("https://") && !program.install().unix.is_empty() && !program.install().windows.is_empty());
            assert!(![program.label(), program.login(), program.logout(), program.accounts()].contains(&""));
        }
        assert_eq!(Program::parse("claude"), None);
    }

    #[test]
    fn a_message_cannot_end_the_questions() {
        assert!(skips_questions("  /YOLO on") && skips_questions("/allow-all") && skips_questions("/permissions allow-all"));
        assert!(!skips_questions("what does /yolo do?") && !skips_questions("/help"));
    }
}

//! The ways to a model that a person can sign in to, in one list for the terminal, the shell and
//! the page.
//!
//! A plan is only used through the program that its vendor made for it, with that program's own
//! login, or through what the vendor offers to other programs. Where neither exists the list says
//! so, and names the way that works. Eva never reads or holds the sign-in of such a program. She has
//! one sign-in of her own, under her own name: the one that OpenAI publishes for open-source apps.
//!
//! Every row names the page of the provider that says so, and the day on which somebody read it.

use eva_acp::Program as Agent;

/// How somebody comes to the models of a provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Eva signs in herself, as OpenAI offers it to open-source apps, or Codex does.
    ChatGpt,
    /// The vendor's own program signs in, in the same terminal.
    Program(&'static Program),
    /// OpenRouter's page gives Eva a key of her own.
    OpenRouter,
    /// A key of this service.
    Key(&'static Service),
    /// A key, and Eva finds out of which service.
    AnyKey,
    /// A service that is not in this list, by its address.
    Address,
    /// The sign-in of the Google Cloud CLI, and a project.
    GoogleCloud,
    /// A key of Vertex AI.
    VertexKey,
    /// Model servers that run without any account.
    Here,
    /// It cannot be used, and why.
    No(&'static str),
}

/// A program of a vendor that keeps the sign-in.
#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    pub command: &'static str,
    /// How the vendor calls it, with whose it is.
    pub name: &'static str,
    /// The vendor's own command that installs it, for macOS and Linux and for Windows.
    pub install: Install,
    /// The coding agent that Eva talks to through this program, when it is one of those.
    pub agent: Option<Agent>,
    pub login: &'static [&'static str],
    /// The same where no browser can open, when the program needs to be told.
    pub far: &'static [&'static str],
    pub logout: &'static [&'static str],
    /// It ends well when somebody is signed in. Empty when the program has no such command.
    pub status: &'static [&'static str],
    /// What the person types in the program itself to sign in, and to sign out, when its command
    /// alone does not do it.
    pub inside: (&'static str, &'static str),
}

impl Program {
    /// What the running Eva calls it.
    pub fn engine(&self) -> &'static str {
        self.agent.map_or(self.command, Agent::id)
    }

    /// `Claude Code` of `Claude Code, Anthropic's program`.
    pub fn short(&self) -> &'static str {
        self.name.split(',').next().unwrap_or(self.command)
    }

    /// Those that Eva talks to in one and the same way. Their facts stand in `eva-acp`.
    const fn of_agent(agent: Agent, name: &'static str, login: &'static [&'static str], logout: &'static [&'static str], inside: (&'static str, &'static str)) -> Self {
        let from = agent.install();
        // A page is no command. Then the person gets the page.
        let page = matches!(from.windows.as_bytes(), [b'h', b't', b't', b'p', b's', ..]);
        let install = Install { unix: from.unix, windows: if page { "" } else { from.windows }, page: from.page };
        Self { command: agent.binary(), name, install, agent: Some(agent), login, far: login, logout, status: &[], inside }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Install {
    pub unix: &'static str,
    /// What PowerShell runs. Empty when the vendor has no command for Windows.
    pub windows: &'static str,
    /// Where the vendor describes how to install it.
    pub page: &'static str,
}

impl Install {
    pub fn here(&self) -> &'static str {
        if cfg!(windows) { self.windows } else { self.unix }
    }
}

pub const CODEX: Program = Program {
    command: "codex",
    name: "Codex, OpenAI's program",
    install: Install {
        unix: "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        windows: "irm https://chatgpt.com/codex/install.ps1 | iex",
        page: "https://developers.openai.com/codex/cli",
    },
    agent: None,
    login: &["login"],
    far: &["login", "--device-auth"],
    logout: &["logout"],
    status: &["login", "status"],
    inside: ("", ""),
};

pub const CLAUDE: Program = Program {
    command: "claude",
    name: "Claude Code, Anthropic's program",
    install: Install {
        unix: "curl -fsSL https://claude.ai/install.sh | bash",
        windows: "irm https://claude.ai/install.ps1 | iex",
        page: "https://code.claude.com/docs/en/setup",
    },
    agent: None,
    login: &["auth", "login"],
    far: &["auth", "login"],
    logout: &["auth", "logout"],
    status: &["auth", "status"],
    inside: ("", ""),
};

pub const ANTIGRAVITY: Program = Program {
    command: "agy",
    name: "Antigravity, Google's program",
    install: Install {
        unix: "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        windows: "irm https://antigravity.google/cli/install.ps1 | iex",
        page: "https://antigravity.google/docs/cli",
    },
    agent: None,
    login: &["login"],
    far: &["login", "--no-browser"],
    logout: &["logout"],
    status: &["login", "--status"],
    inside: ("", ""),
};

pub const GCLOUD: Program = Program {
    command: "gcloud",
    name: "the Google Cloud CLI",
    install: Install {
        unix: "curl https://sdk.cloud.google.com | bash",
        // Google offers a window for it there, and no command.
        windows: "",
        page: "https://cloud.google.com/sdk/docs/install",
    },
    agent: None,
    login: &["auth", "application-default", "login"],
    far: &["auth", "application-default", "login", "--no-launch-browser"],
    logout: &["auth", "application-default", "revoke"],
    // It would print a token, so nobody asks. Eva only looks whether the sign-in is there.
    status: &[],
    inside: ("", ""),
};

pub const COPILOT: Program = Program::of_agent(Agent::Copilot, "Copilot CLI, GitHub's program", &["login"], &[], ("", "/logout"));
/// Over SSH it shows a code by itself when it is told.
pub const GROK: Program = Program { far: &["login", "--device-code"], ..Program::of_agent(Agent::Grok, "Grok Build, xAI's program", &["login"], &["logout"], ("", "")) };
pub const CURSOR: Program = Program::of_agent(Agent::Cursor, "Cursor's command-line program", &["login"], &["logout"], ("", ""));
pub const KIMI_CODE: Program = Program::of_agent(Agent::Kimi, "Kimi Code, Moonshot's program", &["login"], &[], ("", "/logout"));
pub const QWEN_CODE: Program = Program::of_agent(Agent::Qwen, "Qwen Code, Alibaba's program", &[], &[], ("/auth", "/logout"));
pub const OPENCODE: Program = Program::of_agent(Agent::OpenCode, "OpenCode", &["auth", "login"], &["auth", "logout"], ("", ""));
pub const GOOSE: Program = Program::of_agent(Agent::Goose, "Goose", &["configure"], &["configure"], ("", ""));
pub const GEMINI_CLI: Program = Program::of_agent(Agent::Gemini, "Gemini CLI, Google's program", &[], &[], ("/auth", "/auth"));

/// A service that is used with a key. The key goes to this address and nowhere else.
#[derive(Debug, PartialEq, Eq)]
pub struct Service {
    /// What the running Eva calls it. Empty when she only knows it by its address.
    pub kind: &'static str,
    pub name: &'static str,
    pub address: &'static str,
    /// Where a person makes a key.
    pub page: &'static str,
    /// How a key of this service begins, when no other service has such keys.
    pub begins: &'static [&'static str],
    /// The models that the list begins with.
    pub first: &'static [&'static str],
}

pub const OPENROUTER: Service = Service { kind: "openrouter", name: "OpenRouter", address: "https://openrouter.ai/api/v1", page: "https://openrouter.ai/keys", begins: &["sk-or-"], first: &["openrouter/auto"] };
pub const GEMINI: Service = Service { kind: "gemini", name: "Google Gemini", address: "https://generativelanguage.googleapis.com/v1beta/openai", page: "https://aistudio.google.com/apikey", begins: &[], first: &["gemini-helium"] };
pub const OPENAI: Service = Service { kind: "openai_api", name: "OpenAI", address: "https://api.openai.com/v1", page: "https://platform.openai.com/api-keys", begins: &["sk-proj-", "sk-svcacct-"], first: &[] };
pub const ANTHROPIC: Service = Service { kind: "anthropic", name: "Anthropic", address: "https://api.anthropic.com/v1", page: "https://platform.claude.com/settings/keys", begins: &["sk-ant-api", "sk-ant-admin"], first: &["claude-opus-5-6"] };
pub const XAI: Service = Service { kind: "xai", name: "xAI", address: "https://api.x.ai/v1", page: "https://console.x.ai", begins: &["xai-"], first: &["grok-4.7"] };
pub const DEEPSEEK: Service = Service { kind: "deepseek", name: "DeepSeek", address: "https://api.deepseek.com/v1", page: "https://platform.deepseek.com/api_keys", begins: &[], first: &["deepseek-flash"] };
pub const MISTRAL: Service = Service { kind: "mistral", name: "Mistral", address: "https://api.mistral.ai/v1", page: "https://console.mistral.ai/api-keys", begins: &[], first: &[] };
pub const GROQ: Service = Service { kind: "groq", name: "Groq", address: "https://api.groq.com/openai/v1", page: "https://console.groq.com/keys", begins: &["gsk_"], first: &[] };
pub const TOGETHER: Service = Service { kind: "together", name: "Together", address: "https://api.together.ai/v1", page: "https://api.together.ai/settings/api-keys", begins: &["tgp_v1_"], first: &[] };
pub const KIMI: Service = Service { kind: "", name: "Kimi Code", address: "https://api.kimi.ai/coding/v1", page: "https://www.kimi.com/code/console", begins: &[], first: &[] };
/// Somebody who made the plan in China has a key that only this address takes.
pub const KIMI_CHINA: Service = Service { kind: "", name: "Kimi Code China", address: "https://api.kimi.com/coding/v1", page: "https://www.kimi.com/code/console", begins: &[], first: &[] };
pub const MINIMAX: Service = Service { kind: "", name: "MiniMax", address: "https://api.minimax.io/v1", page: "https://platform.minimax.io/console/plan", begins: &["sk-cp-", "sk-api-"], first: &["MiniMax-M4"] };
pub const HUGGING_FACE: Service = Service { kind: "", name: "Hugging Face", address: "https://router.huggingface.co/v1", page: "https://huggingface.co/settings/tokens", begins: &["hf_"], first: &[] };
pub const MOONSHOT: Service = hosted("Moonshot", "https://api.moonshot.ai/v1", "https://platform.kimi.ai/console/api-keys", &[]);
pub const MOONSHOT_CHINA: Service = hosted("Moonshot China", "https://api.moonshot.cn/v1", "https://platform.kimi.com/console/api-keys", &[]);
pub const ZAI: Service = hosted("Z.AI", "https://api.z.ai/api/paas/v4", "https://z.ai/manage-apikey/apikey-list", &[]);
pub const QWEN: Service = hosted("Qwen", "https://dashscope-intl.aliyuncs.com/compatible-mode/v1", "https://modelstudio.console.alibabacloud.com/", &[]);
/// Both plans have keys that begin with `sk-sp-`, so only the person knows which one it is.
pub const QWEN_CODING: Service = hosted("Qwen Coding Plan", "https://coding-intl.dashscope.aliyuncs.com/v1", "https://modelstudio.console.alibabacloud.com/ap-southeast-1/subscription/coding-plan", &[]);
pub const QWEN_TOKENS: Service = hosted("Qwen Token Plan", "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1", "https://modelstudio.console.alibabacloud.com/subscription/token-plan/personal", &[]);
pub const OPENCODE_GO: Service = hosted("OpenCode Go", "https://opencode.ai/inference/go/v1", "https://opencode.ai/console", &[]);
pub const OPENCODE_ZEN: Service = hosted("OpenCode Zen", "https://opencode.ai/inference/v1", "https://opencode.ai/console", &[]);
pub const FIREWORKS: Service = hosted("Fireworks", "https://api.fireworks.ai/inference/v1", "https://app.fireworks.ai/settings/users/api-keys", &["fw_"]);
pub const CEREBRAS: Service = hosted("Cerebras", "https://api.cerebras.ai/v1", "https://cloud.cerebras.ai", &["csk-"]);
pub const NVIDIA: Service = hosted("NVIDIA", "https://integrate.api.nvidia.com/v1", "https://build.nvidia.com/settings/api-keys", &["nvapi-"]);
pub const SAMBANOVA: Service = hosted("SambaNova", "https://api.sambanova.ai/v1", "https://cloud.sambanova.ai/apis", &[]);
pub const DEEPINFRA: Service = hosted("DeepInfra", "https://api.deepinfra.com/v1/openai", "https://deepinfra.com/dash/keys", &["sk-di-"]);
pub const NOVITA: Service = hosted("Novita", "https://api.novita.ai/openai/v1", "https://novita.ai/settings/key-management", &[]);
pub const NEBIUS: Service = hosted("Nebius", "https://api.tokenfactory.nebius.com/v1", "https://tokenfactory.nebius.com/project/api-keys", &[]);
pub const BASETEN: Service = hosted("Baseten", "https://inference.baseten.co/v1", "https://app.baseten.co/settings/api_keys", &["b10_"]);
pub const SILICONFLOW: Service = hosted("SiliconFlow", "https://api.siliconflow.com/v1", "https://cloud.siliconflow.com/account/ak", &[]);
pub const HYPERBOLIC: Service = hosted("Hyperbolic", "https://api.hyperbolic.ai/inference/v1", "https://app.hyperbolic.ai/settings/api-keys", &["sk_live_"]);
pub const COHERE: Service = hosted("Cohere", "https://api.cohere.ai/compatibility/v1", "https://dashboard.cohere.com/api-keys", &[]);
pub const OLLAMA_CLOUD: Service = hosted("Ollama Cloud", "https://ollama.com/v1", "https://ollama.com/settings/keys", &[]);
pub const VERCEL: Service = hosted("Vercel Gateway", "https://ai-gateway.vercel.sh/v1", "https://vercel.com/dashboard/ai-gateway", &[]);
pub const REQUESTY: Service = hosted("Requesty", "https://router.requesty.ai/v1", "https://app.requesty.ai", &["rqsty-"]);
pub const POE: Service = hosted("Poe", "https://api.poe.com/v1", "https://poe.com/api/keys", &[]);
pub const VENICE: Service = hosted("Venice", "https://api.venice.ai/api/v1", "https://venice.ai/settings/api", &[]);
pub const STEPFUN: Service = hosted("StepFun", "https://api.stepfun.ai/v1", "https://platform.stepfun.ai/interface-key", &[]);
pub const UPSTAGE: Service = hosted("Upstage", "https://api.upstage.ai/v1", "https://console.upstage.ai/api-keys", &[]);

/// A service that the running Eva only knows by its address.
const fn hosted(name: &'static str, address: &'static str, page: &'static str, begins: &'static [&'static str]) -> Service {
    Service { kind: "", name, address, page, begins, first: &[] }
}

/// Every service that takes a key, for the question which one a key belongs to. The plans with a
/// condition come last.
pub const SERVICES: [&Service; 37] = [
    &OPENAI, &ANTHROPIC, &GEMINI, &OPENROUTER, &DEEPSEEK, &XAI, &MISTRAL, &GROQ, &TOGETHER, &HUGGING_FACE, &FIREWORKS, &CEREBRAS, &NVIDIA, &SAMBANOVA,
    &DEEPINFRA, &NOVITA, &NEBIUS, &BASETEN, &SILICONFLOW, &HYPERBOLIC, &MOONSHOT, &MOONSHOT_CHINA, &ZAI, &QWEN, &COHERE, &OLLAMA_CLOUD, &VERCEL, &REQUESTY, &POE,
    &VENICE, &STEPFUN, &UPSTAGE, &OPENCODE_ZEN, &OPENCODE_GO, &KIMI, &KIMI_CHINA, &MINIMAX,
];
/// Never offered for a key that nobody knows: their providers name the programs that they support.
pub const WITH_CARE: [&Service; 2] = [&QWEN_CODING, &QWEN_TOKENS];

/// One row of the list.
#[derive(Debug, PartialEq, Eq)]
pub struct SignIn {
    /// What stands behind `/login`.
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// Other words that find it.
    pub words: &'static [&'static str],
    /// It is found by typing only.
    pub rare: bool,
    pub way: Way,
    /// What the person has to know before anything is asked or kept.
    pub note: &'static str,
    /// The page of the provider that says how this may be used, and the day on which it was read.
    pub proof: &'static str,
    pub seen: &'static str,
}

/// The day on which the pages of this list were read last. A row that was read on another day says so.
const SEEN: &str = "2026-12-26";

impl SignIn {
    /// The service that takes the key of this row.
    pub fn service(&self) -> Option<&'static Service> {
        match self.way {
            Way::OpenRouter => Some(&OPENROUTER),
            Way::Key(service) => Some(service),
            _ => None,
        }
    }

    /// The word that chooses it as the one who answers.
    pub fn answers_as(&self) -> &'static str {
        match self.way {
            Way::Program(Program { agent: Some(agent), .. }) => agent.id(),
            _ => self.id,
        }
    }

    const fn common(self) -> Self {
        Self { rare: false, ..self }
    }

    const fn note(self, note: &'static str) -> Self {
        Self { note, ..self }
    }
}

const fn row(id: &'static str, name: &'static str, about: &'static str, words: &'static [&'static str], way: Way, proof: &'static str) -> SignIn {
    SignIn { id, name, about, words, rare: true, way, note: "", proof, seen: SEEN }
}

const fn key(id: &'static str, service: &'static Service, about: &'static str, words: &'static [&'static str], proof: &'static str) -> SignIn {
    row(id, service.name, about, words, Way::Key(service), proof)
}

const BY_HAND: &str = "This plan is for work that you sit at. Its provider does not want it used for routines and other steps that run alone.";
const NOT_NAMED: &str = "Alibaba Cloud names the tools that it supports with this plan, and Eva is not among them. It may refuse or limit the account. Eva uses her own name there. Work that runs without you, such as routines, is forbidden with this plan.";

pub const ALL: &[SignIn] = &[
    row("chatgpt", "ChatGPT", "your plan, in the browser", &["gpt", "codex", "plus", "pro", "openai"], Way::ChatGpt, "https://developers.openai.com/siwc/token-sharing-open-source").common(),
    row("claude", "Claude Code", "your Claude plan", &["opus", "sonnet", "max", "pro"], Way::Program(&CLAUDE), "https://code.claude.com/docs/en/legal-and-compliance").common()
        .note("A Claude plan answers only through Claude Code, Anthropic's own program."),
    row("openrouter", "OpenRouter", "many models, in the browser", &[], Way::OpenRouter, "https://openrouter.ai/docs/guides/overview/auth/oauth").common(),
    row("gemini", "Google Gemini", "a key", &["ai studio"], Way::Key(&GEMINI), "https://ai.google.dev/gemini-api/docs/openai").common(),
    row("key", "Another key", "Eva finds its service", &["api", "token", "paste"], Way::AnyKey, "https://developers.openai.com/api/reference/overview").common(),
    row("local", "This computer", "Ollama, LM Studio and others", &["local", "ollama", "lm studio", "llama.cpp", "vllm", "server", "free"], Way::Here, "https://docs.ollama.com/api/authentication").common(),
    row("google-cloud", "Google Cloud", "Gemini: key, file or sign-in", &["vertex", "gcloud", "gemini", "service account", "key"], Way::GoogleCloud, "https://docs.cloud.google.com/docs/authentication/set-up-adc-local-dev-environment"),
    row("vertex", "Vertex AI key", "one key for Gemini", &["google cloud", "gemini"], Way::VertexKey, "https://docs.cloud.google.com/gemini/platform/models/start/api-keys"),
    row("antigravity", "Antigravity", "your Google AI plan", &["agy", "gemini", "google"], Way::Program(&ANTIGRAVITY), "https://antigravity.google/docs/faq")
        .note("A Google AI plan answers only through Antigravity, Google's own program."),
    row("copilot", "GitHub Copilot", "your plan, its own program", &["github"], Way::Program(&COPILOT), "https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server"),
    row("grok", "Grok Build", "your Grok plan, its program", &["supergrok", "xai", "plan"], Way::Program(&GROK), "https://docs.grok.com/build/overview")
        .note("A Grok plan answers only through Grok's own program. Eva herself works with a key of xAI."),
    row("cursor", "Cursor", "your plan, its own program", &[], Way::Program(&CURSOR), "https://cursor.com/cli")
        .note("The page of Cursor says that Cursor is Grok Build now. Its own program can still be installed there."),
    row("kimi", "Kimi Code", "your plan, its own program", &["moonshot"], Way::Program(&KIMI_CODE), "https://www.kimi.com/code/docs/en/"),
    row("qwen", "Qwen Code", "a key in its own program", &["alibaba"], Way::Program(&QWEN_CODE), "https://qwenlm.github.io/qwen-code-docs/en/users/configuration/auth/"),
    row("opencode", "OpenCode", "what you set up there", &[], Way::Program(&OPENCODE), "https://opencode.ai/docs/cli/acp/"),
    row("goose", "Goose", "what you set up there", &["block"], Way::Program(&GOOSE), "https://goose-docs.ai/docs/getting-started/providers/"),
    row("gemini-cli", "Gemini CLI", "a key or a company plan", &["google", "code assist"], Way::Program(&GEMINI_CLI), "https://geminicli.com/docs/get-started/authentication/"),
    key("openai", &OPENAI, "a key", &["gpt", "api"], "https://developers.openai.com/api/reference/overview"),
    key("anthropic", &ANTHROPIC, "a key", &["claude", "api"], "https://platform.claude.com/docs/en/api/overview"),
    key("xai", &XAI, "a key", &["grok", "api"], "https://docs.grok.com/developers/rest-api-reference/inference"),
    key("deepseek", &DEEPSEEK, "a key", &["api"], "https://api-docs.deepseek.com/"),
    key("mistral", &MISTRAL, "a key, with a Pro plan too", &["devstral", "api"], "https://docs.mistral.ai/vibe/code/cli/api-keys-profiles"),
    key("groq", &GROQ, "a key", &["api"], "https://console.groq.com/docs/openai"),
    key("together", &TOGETHER, "a key", &["api"], "https://docs.together.ai/docs/openai-api-compatibility"),
    key("huggingface", &HUGGING_FACE, "an access token", &["hf"], "https://huggingface.co/docs/inference-providers/index"),
    key("fireworks", &FIREWORKS, "a key", &["api"], "https://docs.fireworks.ai/tools-sdks/openai-compatibility"),
    key("cerebras", &CEREBRAS, "a key", &["api"], "https://inference-docs.cerebras.ai/resources/openai"),
    key("nvidia", &NVIDIA, "a key", &["nim", "api"], "https://build.nvidia.com/openai/gpt-oss-120b"),
    key("sambanova", &SAMBANOVA, "a key", &["api"], "https://docs.sambanova.ai/docs/en/get-started/api-keys-urls"),
    key("deepinfra", &DEEPINFRA, "a key", &["api"], "https://docs.deepinfra.com/chat/overview"),
    key("novita", &NOVITA, "a key", &["api"], "https://docs.novita.ai/guides/llm-api"),
    key("nebius", &NEBIUS, "a key", &["token factory", "api"], "https://docs.tokenfactory.nebius.com/quickstart"),
    key("baseten", &BASETEN, "a key", &["api"], "https://docs.baseten.co/development/model-apis/overview"),
    key("siliconflow", &SILICONFLOW, "a key", &["api"], "https://docs.siliconflow.com/en/userguide/quickstart"),
    key("hyperbolic", &HYPERBOLIC, "a key", &["api"], "https://www.hyperbolic.ai/docs/inference/quickstart"),
    key("moonshot", &MOONSHOT, "a key for Kimi models", &["kimi", "api"], "https://platform.kimi.ai/docs/api/overview"),
    key("moonshot-china", &MOONSHOT_CHINA, "a key for Kimi models", &["kimi", "api"], "https://platform.kimi.com/docs/api/overview"),
    key("zai", &ZAI, "a key that you pay by use", &["glm", "zhipu", "api"], "https://docs.z.ai/guides/develop/openai/python"),
    // A key belongs to one region. Lasting use goes better through the address of a workspace.
    row("qwen-key", "Qwen key", "a key, Singapore", &["alibaba", "dashscope", "model studio", "api"], Way::Key(&QWEN), "https://www.alibabacloud.com/help/en/model-studio/regions")
        .note("This is the address for Singapore. For another region, or for the address of your own workspace, take \"Another address\" in the list."),
    key("cohere", &COHERE, "a key", &["command", "api"], "https://docs.cohere.com/docs/compatibility-api"),
    key("ollama-cloud", &OLLAMA_CLOUD, "a key for its cloud", &["api"], "https://docs.ollama.com/api/openai-compatibility"),
    key("vercel", &VERCEL, "many models, a key", &["ai gateway", "api"], "https://vercel.com/docs/ai-gateway/sdks-and-apis/openai-chat-completions"),
    key("requesty", &REQUESTY, "many models, a key", &["api"], "https://docs.requesty.ai/quickstart"),
    key("poe", &POE, "many models, a key", &["api"], "https://creator.poe.com/docs/external-applications/openai-compatible-api"),
    key("venice", &VENICE, "a key", &["api"], "https://docs.venice.ai/overview/getting-started"),
    key("stepfun", &STEPFUN, "a key", &["api"], "https://platform.stepfun.ai/docs/en/guide/openai"),
    key("upstage", &UPSTAGE, "a key", &["solar", "api"], "https://console.upstage.ai/docs/getting-started"),
    key("opencode-zen", &OPENCODE_ZEN, "many models, a key", &["api"], "https://opencode.ai/docs/console/models/")
        .note("The free models of OpenCode Zen answer only OpenCode itself. The others answer Eva too."),
    key("opencode-go", &OPENCODE_GO, "your plan, for coding", &["coding plan"], "https://opencode.ai/docs/console/go/"),
    row("kimi-plan", "Kimi plan key", "your plan, not for routines", &["moonshot", "kimi code"], Way::Key(&KIMI), "https://www.kimi.com/en/help/kimi-code/membership-guide").note(BY_HAND),
    row("kimi-plan-china", "Kimi plan China", "your plan, not for routines", &["moonshot", "kimi code"], Way::Key(&KIMI_CHINA), "https://www.kimi.com/en/help/kimi-code/membership-guide").note(BY_HAND),
    key("minimax", &MINIMAX, "a key, or your plan", &["m plan", "api"], "https://platform.minimax.io/docs/m-plan/faq")
        .note("The M Plan of MiniMax is made for work that you sit at. For routines MiniMax recommends a key that you pay by use."),
    key("qwen-coding", &QWEN_CODING, "your plan, with care", &["alibaba"], "https://www.alibabacloud.com/help/en/model-studio/coding-plan").note(NOT_NAMED),
    key("qwen-tokens", &QWEN_TOKENS, "your plan, with care", &["alibaba"], "https://www.alibabacloud.com/help/en/model-studio/more-tools").note(NOT_NAMED),
    // Its terms forbid the plan in every program that Z.AI does not name, and call for a block.
    row("zai-plan", "Z.AI plan", "in the programs Z.AI names", &["glm", "zhipu", "coding plan"],
        Way::No("Z.AI allows its plan only in the programs that it names, and Eva is not one of them. The plan works in OpenCode, Goose and Claude Code, which Eva can run. In Eva herself a key of Z.AI that you pay by use works."), "https://docs.z.ai/devpack/usage-policy"),
    row("address", "Another address", "any service, by its address", &["custom", "server", "url", "openai compatible", "base url", "endpoint"], Way::Address, "https://developers.openai.com/api/reference/overview"),
];

/// The one that these words name. The exact name comes first, then the only one that is also called
/// so, then the only one that has all of the words.
pub fn find(words: &str) -> Option<&'static SignIn> {
    let words = words.trim().to_lowercase();
    if words.is_empty() {
        return None;
    }
    let exact = |one: &&SignIn| one.id == words || one.name.to_lowercase() == words;
    if let Some(one) = ALL.iter().find(exact) {
        return Some(one);
    }
    let mut called = ALL.iter().filter(|one| one.words.contains(&words.as_str()));
    if let (Some(one), None) = (called.next(), called.next()) {
        return Some(one);
    }
    let mut close = ALL.iter().filter(|one| {
        let text = format!("{} {} {} {}", one.id, one.name, one.about, one.words.join(" ")).to_lowercase();
        words.split_whitespace().all(|word| text.contains(word))
    });
    close.next().filter(|_| close.next().is_none())
}

/// The service that a key belongs to, only when its beginning says it for certain.
pub fn service_of(key: &str) -> Option<&'static Service> {
    SERVICES.iter().copied().find(|service| service.begins.iter().any(|begin| key.trim().starts_with(begin)))
}

/// The row that says why no key may go to this address, when its provider forbids that.
pub fn closed(address: &str) -> Option<&'static SignIn> {
    let address = address.trim().to_lowercase();
    let address = address.split_once("://").map_or(address.as_str(), |(_, rest)| rest);
    ["api.z.ai/api/coding", "open.bigmodel.cn/api/coding"].iter().any(|plan| address.starts_with(plan)).then(|| find("zai-plan")).flatten()
}

/// The same as a sentence for the person.
pub fn why_closed(address: &str) -> Option<&'static str> {
    match closed(address)?.way {
        Way::No(why) => Some(why),
        _ => None,
    }
}

/// The service at this address, when it is one of the list.
pub fn service_at(address: &str) -> Option<&'static Service> {
    let address = address.trim().trim_end_matches('/');
    SERVICES.iter().copied().chain(WITH_CARE).find(|service| service.address.eq_ignore_ascii_case(address))
}

/// The token of a Claude plan. It belongs to Claude Code, and Eva takes none of them.
pub fn is_plan_token(key: &str) -> bool {
    let key = key.trim();
    key.starts_with("sk-ant-") && !ANTHROPIC.begins.iter().any(|begin| key.starts_with(begin))
}

/// How keys begin, also those of services whose beginning says nothing certain.
const KEYS: [&str; 13] = ["sk-", "sk_", "gsk_", "xai-", "hf_", "AIza", "AQ.", "fw_", "csk-", "nvapi-", "rqsty-", "b10_", "tgp_"];

/// Whether a word looks like a key, so that nobody shows it, keeps it or sends it on.
pub fn looks_like_key(word: &str) -> bool {
    let word = word.trim();
    let begins = KEYS.iter().any(|begin| word.starts_with(begin)) && word.len() >= 12;
    let mixed = word.len() >= 28 && word.bytes().any(|b| b.is_ascii_digit()) && word.bytes().any(|b| b.is_ascii_alphabetic());
    (begins || mixed) && word.bytes().all(|b| b.is_ascii_graphic()) && !word.contains("://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_found_by_its_name_and_short_enough_for_a_narrow_window() {
        for one in ALL {
            assert_eq!(find(one.id), Some(one));
            assert_eq!(find(one.name), Some(one));
            assert!(one.name.len() <= 16 && one.about.len() <= 30, "{}", one.id);
            assert_eq!(ALL.iter().filter(|other| other.id == one.id).count(), 1);
        }
        assert_eq!(find("codex").unwrap().id, "chatgpt");
        assert_eq!(find("ollama").unwrap().id, "local");
        assert_eq!(find("grok").unwrap().id, "grok", "the program has this name");
        assert_eq!(find("api"), None);
        assert_eq!(find("glm"), None, "a key and a plan, so the list asks");
        assert_eq!(find("nobody"), None);
        assert_eq!(find(""), None);
    }

    #[test]
    fn every_row_names_the_page_that_proves_it_and_the_day_on_which_it_was_read() {
        let day = |seen: &str| seen.len() == 10 && seen.starts_with("20") && seen.bytes().enumerate().all(|(at, b)| if matches!(at, 4 | 7) { b == b'-' } else { b.is_ascii_digit() });
        for one in ALL {
            assert!(one.proof.starts_with("https://") && one.proof.len() > 14 && !one.proof.contains(' '), "{}", one.id);
            assert!(day(one.seen), "{}", one.id);
            // One line, and a whole sentence.
            assert!(one.note.is_empty() || (one.note.ends_with('.') && !one.note.contains('\n')), "{}", one.id);
        }
    }

    #[test]
    fn a_plan_that_its_provider_ties_to_programs_goes_no_other_way() {
        let way = |id: &str| find(id).unwrap().way;
        assert_eq!((way("claude"), way("antigravity"), way("grok")), (Way::Program(&CLAUDE), Way::Program(&ANTIGRAVITY), Way::Program(&GROK)));
        assert!(matches!(way("zai-plan"), Way::No(why) if why.contains("only in the programs that it names") && why.contains("OpenCode")));
        assert!(!SERVICES.iter().chain(&WITH_CARE).any(|service| closed(service.address).is_some()));
        assert_eq!(closed("https://api.z.ai/api/coding/paas/v4/").unwrap().id, "zai-plan");
        assert!(why_closed(" API.z.ai/api/coding/paas/v4").is_some() && why_closed("https://api.z.ai/api/paas/v4").is_none());
        assert_eq!(service_at("https://api.z.ai/api/paas/v4/"), Some(&ZAI));
        for service in WITH_CARE {
            let row = ALL.iter().find(|one| one.way == Way::Key(service)).unwrap();
            assert!(row.note.contains("Eva is not among them") && row.note.contains("refuse or limit the account") && row.note.contains("her own name"));
            assert!(!SERVICES.contains(&service), "nobody is asked whether a key belongs there");
        }
    }

    #[test]
    fn every_agent_and_every_service_has_one_row() {
        for agent in Agent::ALL {
            let rows: Vec<_> = ALL.iter().filter(|one| matches!(one.way, Way::Program(program) if program.agent == Some(agent))).collect();
            assert_eq!(rows.len(), 1, "{}", agent.id());
            let Way::Program(program) = rows[0].way else { unreachable!() };
            assert_eq!((rows[0].answers_as(), program.engine(), program.command), (agent.id(), agent.id(), agent.binary()));
            // The words behind the name of the program are the ones that its own table names.
            for (words, typed) in [(agent.login(), (program.login, program.inside.0)), (agent.logout(), (program.logout, program.inside.1))] {
                let command = [&[program.command], typed.0].concat().join(" ");
                assert!(words == command || words == format!("{command}, then {}", typed.1), "{words}");
            }
            assert!(program.install.unix.len() > 20 && !program.install.windows.starts_with("https://"));
        }
        for service in SERVICES.iter().copied().chain(WITH_CARE) {
            let rows = ALL.iter().filter(|one| one.service() == Some(service)).count();
            assert_eq!(rows, 1, "{}", service.name);
            assert!(service.address.starts_with("https://") && !service.address.ends_with('/') && service.page.starts_with("https://"));
            assert_eq!(SERVICES.iter().chain(&WITH_CARE).filter(|other| other.address == service.address).count(), 1, "{}", service.name);
        }
    }

    #[test]
    fn a_key_goes_only_to_the_service_that_its_beginning_names() {
        for (key, name) in [("sk-or-v1-demo", "OpenRouter"), ("sk-ant-api03-demo", "Anthropic"), ("sk-proj-demo", "OpenAI"), ("gsk_demo", "Groq"), ("xai-demo", "xAI"), ("hf_demo", "Hugging Face")] {
            assert_eq!(service_of(key).map(|service| service.name), Some(name));
        }
        // More than one service has keys like these.
        for key in ["sk-demo", "AIzaDemo", "demo", ""] {
            assert_eq!(service_of(key), None, "{key}");
        }
        // The token of a Claude plan is no key, and Eva has no use for it.
        assert!(service_of("sk-ant-oat01-demo").is_none() && is_plan_token("sk-ant-oat01-demo") && !is_plan_token("sk-ant-api03-demo") && !is_plan_token("sk-ant-admin01-demo"));
        // A Qwen plan never takes a key that somebody pasted without a name.
        assert_eq!(service_of("sk-sp-demo"), None);
    }

    #[test]
    fn a_key_is_known_before_it_is_shown() {
        for key in ["sk-or-v1-0123456789", "gsk_0123456789", "AIzaSyDemo0123456789", "0123456789abcdef0123456789abcdef"] {
            assert!(looks_like_key(key), "{key}");
        }
        for word in ["chatgpt", "chatgpt code", "this computer", "sk-", "openrouter/auto", "https://example.com/0123456789abcdef0123"] {
            assert!(!looks_like_key(word), "{word}");
        }
    }
}

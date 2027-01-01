# Sign in

Type `/login` in a chat, run `eva login` in a shell, or open **Models** on the web page. All three use the same list.

What Eva found on this computer stands first. Six common ways show right away. Type a name to find the rest, or paste a key straight into the list.

## Ways to sign in

Each provider link below was read on 2026-12-26.

| Provider or plan | How Eva signs in | What it costs you | The command | Where the provider says so |
| --- | --- | --- | --- | --- |
| ChatGPT | Eva's own sign-in in your browser, or Codex (`codex`) | Plan | `/login chatgpt` | [OpenAI](https://developers.openai.com/siwc/token-sharing-open-source) |
| Claude Code | Vendor program (`claude`) | Plan | `/login claude` | [Anthropic](https://code.claude.com/docs/en/legal-and-compliance) |
| OpenRouter | Browser (makes a key for Eva), or API key | By use (some free models) | `/login openrouter` | [OpenRouter](https://openrouter.ai/docs/guides/overview/auth/oauth) |
| This computer | No account; finds Ollama, LM Studio, llama.cpp, vLLM | Free on this computer | `/login local` | [Ollama](https://docs.ollama.com/api/authentication) |
| Google Cloud (Vertex AI) | `gcloud` sign-in and a project | By use | `/login google-cloud` | [Google Cloud](https://docs.cloud.google.com/docs/authentication/set-up-adc-local-dev-environment) |
| Vertex AI key | API key (one key for Gemini) | By use | `/login vertex` | [Google Cloud](https://docs.cloud.google.com/gemini/platform/models/start/api-keys) |
| Antigravity | Vendor program (`agy`) | Google AI plan | `/login antigravity` | [Google](https://antigravity.google/docs/faq) |
| GitHub Copilot | Vendor program (`copilot`) | Plan | `/login copilot` | [GitHub](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server) |
| Grok Build | Vendor program (`grok`) | Grok plan (or xAI key) | `/login grok` | [xAI](https://docs.grok.com/build/overview) |
| Cursor | Vendor program (`cursor-agent`) | Paid Cursor plan | `/login cursor` | [Cursor](https://cursor.com/cli) |
| Kimi Code | Vendor program (`kimi`) | Plan (or key in Kimi Code) | `/login kimi` | [Moonshot](https://www.kimi.com/code/docs/en/) |
| Qwen Code | Vendor program (`qwen`) | Key in Qwen Code | `/login qwen` | [Alibaba](https://qwenlm.github.io/qwen-code-docs/en/users/configuration/auth/) |
| OpenCode | Vendor program (`opencode`) | What you set up there | `/login opencode` | [OpenCode](https://opencode.ai/docs/cli/acp/) |
| Goose | Vendor program (`goose`) | What you set up there | `/login goose` | [Goose](https://goose-docs.ai/docs/getting-started/providers/) |
| Gemini CLI | Vendor program (`gemini`) | Key, Vertex AI, or company plan | `/login gemini-cli` | [Google](https://geminicli.com/docs/get-started/authentication/) |
| Mistral | API key | By use, or Pro plan | `/login mistral` | [Mistral](https://docs.mistral.ai/vibe/code/cli/api-keys-profiles) |
| OpenCode Zen | API key (free models answer OpenCode only) | By use | `/login opencode-zen` | [OpenCode](https://opencode.ai/docs/console/models/) |
| OpenCode Go | API key | Plan, for coding | `/login opencode-go` | [OpenCode](https://opencode.ai/docs/console/go/) |
| Kimi plan key, Kimi plan China | API key (not for routines) | Plan | `/login kimi-plan`, `/login kimi-plan-china` | [Moonshot](https://www.kimi.com/en/help/kimi-code/membership-guide) |
| MiniMax | API key (M Plan is for work you sit at) | By use, or M Plan | `/login minimax` | [MiniMax](https://platform.minimax.io/docs/m-plan/faq) |
| Qwen Coding Plan | API key, with care (Eva is not named; no routines) | Plan | `/login qwen-coding` | [Alibaba Cloud](https://www.alibabacloud.com/help/en/model-studio/coding-plan) |
| Qwen Token Plan | API key, with care (Eva is not named; no routines) | Plan | `/login qwen-tokens` | [Alibaba Cloud](https://www.alibabacloud.com/help/en/model-studio/more-tools) |
| Z.AI plan | Not in Eva herself; use OpenCode, Goose or Claude Code | Plan | `/login zai-plan` | [Z.AI](https://docs.z.ai/devpack/usage-policy) |
| Model makers (Google Gemini, OpenAI, Anthropic, xAI, DeepSeek, Moonshot, Moonshot China, Z.AI, Qwen, Cohere, StepFun, Upstage) | API key | By use | Google Gemini `/login gemini`, OpenAI `/login openai`, Anthropic `/login anthropic`, xAI `/login xai`, DeepSeek `/login deepseek`, Moonshot `/login moonshot`, Moonshot China `/login moonshot-china`, Z.AI `/login zai`, Qwen `/login qwen-key`, Cohere `/login cohere`, StepFun `/login stepfun`, Upstage `/login upstage` | [Google Gemini](https://ai.google.dev/gemini-api/docs/openai), [OpenAI](https://developers.openai.com/api/reference/overview), [Anthropic](https://platform.claude.com/docs/en/api/overview), [xAI](https://docs.grok.com/developers/rest-api-reference/inference), [DeepSeek](https://api-docs.deepseek.com/), [Moonshot](https://platform.kimi.ai/docs/api/overview), [Moonshot China](https://platform.kimi.com/docs/api/overview), [Z.AI](https://docs.z.ai/guides/develop/openai/python), [Qwen](https://www.alibabacloud.com/help/en/model-studio/regions), [Cohere](https://docs.cohere.com/docs/compatibility-api), [StepFun](https://platform.stepfun.ai/docs/en/guide/openai), [Upstage](https://console.upstage.ai/docs/getting-started) |
| Model hosts (Groq, Together, Hugging Face, Fireworks, Cerebras, NVIDIA, SambaNova, DeepInfra, Novita, Nebius, Baseten, SiliconFlow, Hyperbolic, Ollama Cloud, Venice) | API key (access token for Hugging Face) | By use | Groq `/login groq`, Together `/login together`, Hugging Face `/login huggingface`, Fireworks `/login fireworks`, Cerebras `/login cerebras`, NVIDIA `/login nvidia`, SambaNova `/login sambanova`, DeepInfra `/login deepinfra`, Novita `/login novita`, Nebius `/login nebius`, Baseten `/login baseten`, SiliconFlow `/login siliconflow`, Hyperbolic `/login hyperbolic`, Ollama Cloud `/login ollama-cloud`, Venice `/login venice` | [Groq](https://console.groq.com/docs/openai), [Together](https://docs.together.ai/docs/openai-api-compatibility), [Hugging Face](https://huggingface.co/docs/inference-providers/index), [Fireworks](https://docs.fireworks.ai/tools-sdks/openai-compatibility), [Cerebras](https://inference-docs.cerebras.ai/resources/openai), [NVIDIA](https://build.nvidia.com/openai/gpt-oss-120b), [SambaNova](https://docs.sambanova.ai/docs/en/get-started/api-keys-urls), [DeepInfra](https://docs.deepinfra.com/chat/overview), [Novita](https://docs.novita.ai/guides/llm-api), [Nebius](https://docs.tokenfactory.nebius.com/quickstart), [Baseten](https://docs.baseten.co/development/model-apis/overview), [SiliconFlow](https://docs.siliconflow.com/en/userguide/quickstart), [Hyperbolic](https://www.hyperbolic.ai/docs/inference/quickstart), [Ollama Cloud](https://docs.ollama.com/api/openai-compatibility), [Venice](https://docs.venice.ai/overview/getting-started) |
| Multi-model routers (Vercel Gateway, Requesty, Poe) | API key | By use | Vercel Gateway `/login vercel`, Requesty `/login requesty`, Poe `/login poe` | [Vercel Gateway](https://vercel.com/docs/ai-gateway/sdks-and-apis/openai-chat-completions), [Requesty](https://docs.requesty.ai/quickstart), [Poe](https://creator.poe.com/docs/external-applications/openai-compatible-api) |
| Another key | Paste a key; Eva finds its service | By use (or plan) | `/login key` | [OpenAI](https://developers.openai.com/api/reference/overview) |
| Another address | Type any OpenAI-compatible address, then a key if needed | Depends on the service | `/login address` | [OpenAI](https://developers.openai.com/api/reference/overview) |

When a vendor program is missing, `/login` shows the vendor's own install command and runs it only after your yes. It then opens the program's own login in your terminal.

## ChatGPT in two ways

`/login chatgpt` offers two ways, and both can sit side by side. Eva always says which one a model uses: **through Codex** or **Eva's own sign-in**.

### A ChatGPT plan in Eva Native

Eva Native can answer with the models of your ChatGPT plan through Codex (`codex`, checked with version `0.179.0`). Typing `codex` in the list goes straight to this way.

- **What you need:** Codex signed in to ChatGPT (`codex login`, or `/login chatgpt` → **Through Codex**). An API key in Codex does not count as a plan.
- **How it stays Eva's:** Eva runs the unmodified `codex app-server` and never reads its sign-in. Only Eva's tools and approvals apply. Codex's own tools, MCP servers, hooks, plugins, apps, helpers, web search, project notes and memories stay off. Codex stays open for ten minutes after an answer.
- **Where it works:** Chat, Work, routines, agents, `eva run --account chatgpt`, `eva chat --account chatgpt`, and a `kind = "codex"` entry in the [model order](models-and-lanes.md#a-chatgpt-plan-as-a-lane). When nothing else is set up, Eva Native uses it without being told.

### Sign in with ChatGPT in Eva herself

Eva Native can also use your ChatGPT plan without Codex and without a running `eva-d`. OpenAI publishes [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source) for open-source apps that run on your own computer. Eva registers under her own name (`Eva`).

- **How to sign in:** choose **Sign in with your browser** in `/login chatgpt`, or run `eva chatgpt sign-in`. See [`eva chatgpt`](commands.md#eva-chatgpt) for `list`, `models` and `sign-out`.
- **Your plan pays:** Chat, Work, routines and helpers count towards your plan. See and limit usage at [chatgpt.com/settings/usage](https://chatgpt.com/settings/usage). When a limit is reached, Eva says so and never switches silently to a paid API key.
- **Permissions and limits:** if you said no to using the plan, `eva chatgpt sign-in --turn-on --account <NAME>` (or `/login chatgpt`) asks again. OpenAI decides which plans, workspaces and countries can use this sign-in. Each computer signs in for itself.

## Finish sign-in from another device

Open Eva over HTTPS and choose **Models**. Keep the sign-in dialog open on
the device you are using. The account will be available on the computer
running Eva.

- **ChatGPT** — choose **Continue with ChatGPT**. If the last tab cannot reach
  `127.0.0.1`, copy the complete address from that tab. In Eva, paste it into
  **Return address** and choose **Finish sign-in**. Expand **Signing in from
  another device?** if needed. Eva checks the pending sign-in and sends the
  code to OpenAI. It never visits the pasted address.
- **Claude Code** — for a separate profile on a supported host, open the
  sign-in link on this device. Paste the one-time code from the provider into
  the dialog and choose **Submit code**. The running Claude Code program
  handles the code. A profile that uses the host's existing sign-in still
  uses the vendor's terminal login.

Only use the tab you just opened. Keep codes and addresses out of chat
and support tickets. After cancelling or timing out, start a new sign-in.

## Over SSH

No browser opens over SSH, or on Linux without a desktop.

- Add `code` behind a name — for example `/login chatgpt code`, `/login openrouter code`, `/login grok code` or `/login google-cloud code` — to get an address and a code for a browser on another device. Over SSH, Eva picks that way by itself.
- **Eva's own ChatGPT sign-in** has no device code because OpenAI sends the browser back to `127.0.0.1` on Eva's computer. Over SSH, `/login chatgpt` puts **Through Codex** first because Codex has a device code (your OpenAI account or workspace may need [device code sign-in](https://developers.openai.com/codex/auth/#login-on-headless-devices) switched on). To use Eva's own sign-in over SSH, run the `ssh -L <port>:127.0.0.1:<port> <host>` command Eva shows on your other computer and open the link there.
- When no OS key store opens, Eva says so before you paste a key and offers an owner-only file (`<EVA_HOME>/plugin-secrets.json`).

## Plans with a condition

Eva sends her own name (`Eva` and her version) to model services. She never pretends to be another program.

- **Qwen Coding Plan** (`/login qwen-coding`) and **Qwen Token Plan** (`/login qwen-tokens`): Alibaba Cloud names the tools it supports with these plans, and Eva is not among them. Alibaba Cloud may refuse or limit the account. Work that runs without you, such as routines, is forbidden. Eva never guesses that a pasted key belongs here; you must choose the row yourself.
- **Kimi plan key** (`/login kimi-plan`) and **Kimi plan China** (`/login kimi-plan-china`): made for work you sit at. Moonshot does not want these plans used for routines or other steps that run alone. Plans bought in China need `/login kimi-plan-china`.
- **MiniMax** (`/login minimax`): the M Plan is made for work you sit at. For routines, MiniMax recommends a key that you pay by use.
- **OpenCode Zen** (`/login opencode-zen`): its free models answer OpenCode itself only. Its paid models answer Eva too.
- **Qwen API key** (`/login qwen-key`): uses the Singapore address of Model Studio. For another region, or for the address of your own workspace, use `/login address`.
- **Cursor** (`/login cursor`): Cursor's page says Cursor is Grok Build now. Its own program (`cursor-agent`) can still be installed there.

## Ways a provider forbids and what works instead

- **Claude plan:** works only through **Claude Code** (`/login claude`). Eva refuses a Claude plan token (`sk-ant-oat…`) as a key. For Eva Native, use an **Anthropic API key** (`/login anthropic`).
- **Google AI plan:** works only through **Antigravity** (`/login antigravity`). For Gemini in Eva Native, use `/login gemini`, `/login vertex`, or `/login google-cloud`.
- **Grok plan:** works only through **Grok Build** (`/login grok`). For Grok in Eva Native, use an **xAI API key** (`/login xai`).
- **Z.AI plan** (`/login zai-plan`): Z.AI allows its plan only in the programs it names, and Eva is not one of them. Eva does not take the addresses of that plan (`https://api.z.ai/api/coding`, `https://open.bigmodel.cn/api/coding`), also not under `/login address`, in `eva lanes add` or on **Models**. Use the plan in **OpenCode** (`/login opencode`), **Goose** (`/login goose`) or **Claude Code** (`/login claude`), which Eva can run. For Eva Native, use a pay-by-use **Z.AI key** (`/login zai`).

## Another address

`/login address` connects any OpenAI-compatible service by its base URL, such as `https://api.example.com/v1` or a Model Studio workspace address.

- Type the address first; never paste a key there. If you enter a bare host name without a path, Eva tries `/v1` first.
- If the address belongs to a service in the table above, Eva uses that row. If it is a blocked Z.AI plan address, Eva stops and says why.
- Eva checks the address without a key first. If it lists models without a key, Eva asks whether answers need a key or not. Otherwise she asks for the key in a hidden field, checks it once, and keeps it.

## Where keys and sign-ins are kept

- **Vendor programs** (Codex, Claude Code, Antigravity, `gcloud`, and the eight coding agents): each unmodified program keeps its own sign-in. Eva never reads, copies, proxies or stores those tokens. She only runs the program's status command when it has one.
- **Eva's own ChatGPT sign-in:** one private file per account in `<EVA_HOME>/chatgpt/` (`0600` in a `0700` folder on Unix). Sent only to OpenAI. Never in logs, exports, setup transfers or another agent's reach.
- **API keys:** hidden while you type or paste them, checked once with their own service (never tried on other services), and stored in your OS credential vault (Keychain on macOS, Secret Service on Linux, Credential Manager on Windows). Without a vault, Eva asks first and uses `<EVA_HOME>/plugin-secrets.json` (`0600`). A key typed behind `/login` is refused and replaced by dots on screen and in chat history. Behind `eva login` it is refused too, but your shell may keep command history, so make a new key.
- **Environment variables:** Eva can also read keys from environment variables or `<EVA_HOME>/secrets.env` without copying them.

See [Privacy and security](privacy-and-security.md#vendor-sign-ins-and-the-system-vault) for full details.

## Signing out

Run `/logout` in a chat, `eva logout` in a shell, or sign out from a ready row on **Models**. Without a name, Eva shows only what is signed in or has a key. With a name, such as `/logout chatgpt` or `/logout openai`, she goes straight there.

- **Eva's own ChatGPT sign-in:** signs out here and revokes the sign-in at OpenAI (`eva chatgpt sign-out <NAME>`, add `--remove` to forget the account). Only Eva is signed out.
- **Vendor programs:** asks first, then runs the vendor's own logout command (or opens the program and tells you what to type, such as `/logout`). That signs the program out everywhere on this computer.
- **API keys and other addresses:** removes the key and its models from Eva on this computer (`/logout address` for custom addresses). The key stays active at the service until you revoke it there. A key from an environment variable stays in that variable; Eva removes her models and names the variable.

## Models in a folder

After signing in with a coding program, open `/model` in the folder chat. Type the name of the program or model, then choose one of the models it offers. For example, try `/model claude` or `/model antigravity`. With `/usage`, you can see which limits the program reports. Eva shows the value of work covered by a plan separately from charges.

## Two accounts

- **Eva's own ChatGPT sign-in:** choose **Add another account** in `/login chatgpt`, or run `eva chatgpt sign-in` again. Each account has its own file and appears by name in `/model` and `eva chatgpt`.
- **ChatGPT through Codex:** while `eva-d` runs on this computer, choose **Add another account** under `/login chatgpt` → **Through Codex** (or **Models → Add an account**). Eva gives it its own profile folder so your first account stays signed in. When one plan reaches its limit, Eva names the other.
- **Other coding agents and API services:** open **Models → Add an account** and give each account its own name, such as **Studio** and **Personal**. Each account belongs to the computer running Eva.

## More detail

- [More coding agents](more-coding-agents.md) — named profiles, OMP, Pi, switching accounts in Chat, plugins in Codex and Claude, and Work sessions.
- [Models and lanes](models-and-lanes.md) — how Eva Native uses Anthropic Messages, OpenAI Responses, DeepSeek, Vertex AI and model defaults.
- [Commands](commands.md#eva-login-and-eva-logout) — `eva login`, `eva logout`, `eva chatgpt`, `eva accounts`, `/login` and `/logout`.
- [API](api-newer.md#agent-sign-ins-and-chat-destinations) — HTTP routes for ChatGPT and agent profiles.

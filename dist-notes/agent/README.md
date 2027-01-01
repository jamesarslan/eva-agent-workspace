# Eva, the agent for your terminal

**Say what is wrong. Eva works on it until your own test passes, or tells you that it still fails.**

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/@REPOSITORY@/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/@REPOSITORY@/main/install.ps1 | iex
```

Then go to your project in the terminal and type `eva`. She finds llama.cpp, vLLM, LM Studio or Ollama on your computer, or takes [a key or a ChatGPT plan](#give-her-a-model). She [asks before risky steps](#what-eva-does-on-your-computer), and `/undo` puts files back. The install is one program in your own account, [compared with its checksum](#what-the-install-script-does) and easy to [remove](#remove-it).

<p align="center"><img src="images/check-decides.png" width="528" alt="A terminal. Eva changes price.js, runs npm test and reports three tests passed and nothing unverified. Then the check fails with exit code 1. She corrects the rounding, and the check passes on the second of three runs."></p>

*A real run in a sample project, with Muse-Glimmer 1.5 30B on a Radeon RX 9070 XT. The model called it done. The check, a test kept outside the project, found a mistake in the rounding, so Eva went on. “…” marks what was left out.*

Let your own test decide when the work is done:

```sh
eva run --check "npm test" "Fix the bug that makes the test fail. Leave the test unchanged."
```

No test at hand? Say it in your own words: `eva "convert.py prints the wrong total. Find out why and repair it."` You see each change, and `/undo` takes it back.

When the model says that it is finished, Eva runs your command and shows the model any failure, three times at most unless you set more. If it still fails then, she says so and ends with exit code 6. The check decides only what your command tests.

No Eva account, no service in the background, and she never updates herself. You bring the model. You use another agent already? [Coming from Pi, OMP, Claude Code or Codex](#coming-from-pi-omp-claude-code-or-codex) says what is different and when to stay.

## Use a tool server

Connect an MCP server with `eva mcp add` and check `eva plugins list`. Try `eva run "List my connected tools without making changes."` Helpers can read from the same connections. Eva checks arguments before calling a tool and can read structured results even when a server returns no text.

## Give her a model

**A server on your computer** (llama.cpp, vLLM, LM Studio, Ollama): start it, then type `eva`. She finds it on the usual ports. For another address:

```sh
eva lanes add my-server --url http://127.0.0.1:8080/v1 --model MODEL
```

Which model fits your graphics card, with exact settings and measured results: [recipes for RTX 5090, RX 9070 XT and Mac](https://github.com/jamesarslan/local-ai-coding-setup).

**A Gemini key** of Google Vertex AI. Eva asks for the key, tries it once and keeps it in your system's password store. One key brings Gemini 4 Neon, Carbon and Hydrogen:

```sh
eva lanes add gemini --service vertex --key-from-vault
```

`--service anthropic`, `openai` and `openrouter` work the same way with `--model MODEL`. `--key-env NAME` reads a variable instead, and `/settings` (**Accounts and keys**) adds keys in a chat. The service charges you for what you use.

**Sign in from one list.** Type `/login` in a chat or `eva login` in a shell to sign in to ChatGPT (with Eva's own browser sign-in or through Codex), OpenRouter, Google Cloud, an API key service, another address, or a server on this computer. `/logout` and `eva logout` sign out or remove a key.

**A subscription.** Your ChatGPT plan works with Eva's own sign-in (`eva chatgpt sign-in` or `/login chatgpt`), which needs no Codex, or through Codex (`eva run --account chatgpt "…"`). Eva never reads or copies Codex's sign-in. `eva chatgpt sign-out` or `/logout chatgpt` ends Eva's own sign-in. Plans tied to another coding agent (Claude Code, Antigravity, Grok Build, GitHub Copilot and others) work in the whole Eva workspace, where the vendor's own program answers.

Ctrl+X, or `/model`, changes the model while you talk.

## The commands you need most

| Type | To |
| --- | --- |
| `/model` | choose the model and how long it thinks |
| `/undo` | put back the files that Eva changed last in this chat, also without Git. After `eva run`, type `eva -c` first |
| `/mode` | choose what Eva asks before she does it. Shift+Tab does the same |
| `/login` | Sign in to a plan or a service, or see what is ready |
| `/logout` | Sign out, or take a key away |
| `/settings` | Everything you can change, with its value now |
| `eva login`, `eva logout` | Sign in to a plan or a service from one list, or sign out |
| `eva chatgpt` | Eva's own sign-in to a ChatGPT plan: list, sign in, models, sign out |
| `/usage` | see tokens, room and cost |
| `/resume` | go on with an earlier chat |
| `/help` | see everything else. `/` alone opens the list |

Esc stops her.

## Remove it

```sh
sh ~/.local/share/eva-agent/uninstall.sh          # the program; chats and settings stay
sh ~/.local/share/eva-agent/uninstall.sh --all    # the data folder and saved keys too
```

On Windows, with `-All` at the end for everything:

```powershell
& "$env:LOCALAPPDATA\Programs\eva-agent\uninstall.ps1"
```

To update, run the install line again. `eva update --check` says whether there is a newer version.

## Coming from Pi, OMP, Claude Code or Codex

| You type today | In Eva |
| --- | --- |
| `pi`, `omp`, `claude`, `codex` | `eva` |
| `pi "fix the test"` | `eva "fix the test"` |
| `pi -c`, `omp -c`, `claude -c` | `eva -c` goes on with the last chat in this folder |
| `pi -r`, `omp -r`, `claude -r` | `eva -r` lists the earlier chats |
| `pi -p`, `omp -p`, `claude -p`, `codex exec` | `eva -p "fix the test"`, like `eva run`, which has more options. `--output-format stream-json` is for scripts |
| `/model`, `/effort`, `pi --thinking high` | `/model`, `/effort`, `eva --effort high` |
| `AGENTS.md`, `CLAUDE.md` | read as they are. In a folder with both, `AGENTS.md` counts |
| skills in `.agents/skills` or `.claude/skills` | read as they are, and from `.eva/skills` |
| MCP servers | `eva mcp add` with a link, a command or the JSON of a README |

`eva history` shows the sessions that Pi, OMP, Claude Code, Codex and others keep for this folder. `eva import` brings chats from a ChatGPT or Claude data export.

**Why try Eva beside Pi?** Your own command can decide when the work is done (`--check`). `/undo` brings files back, also one that a command deleted. Eva asks before steps that she sees as risky from the first start, where Pi leaves such questions to extensions. It is one program that needs no Node.

**Stay with Pi** if you live in its extensions, packages and themes, or use a sign-in that Eva does not know. In our own test Pi solved 65 of 68 tries and Eva 62 with the same local model. That shows no difference, so do not change because of the numbers.

## What Eva does on your computer

- **She runs as you.** There is no sandbox around her commands. In a container or as another user she can do less harm.
- **She asks before risky steps.** In a project Eva edits files and runs tests alone, and asks before a push, a new package, or deleting outside the project. **Accept edits** asks before other commands than tests and simple reversible ones; **Smart** also runs harmless-looking commands (including `npm install` of listed packages, which can run their scripts). A new install starts in **Smart** with a measured judge, else in **Accept edits**. `/mode` changes it; `eva level safe` asks before every change on this computer, unless full access is on.
- **Smart with no judge** uses fixed rules alone: on 25 December 2026 with the current rules, 60 of 254 known dangerous steps and 7 of 40 unseen ones ran without a question.
- **A second model can look too.** In Smart, **Gemini Decision** looks with an OpenRouter key or a Google Cloud sign-in and project (not an API key of Google). On your own server **Muse Glimmer 1.5 30B** judges for itself; with other local models no hosted judge looks unless `eva judge private on`. On those 25 December sets neither let a dangerous step run (no promise for others). It sees your messages, a neutral folder path, the command, and a file the agent wrote when started; keys stay out. Through Vertex AI, Gemini Decision also sees the closing answer (which can quote files). `eva judge` shows or changes it; `eva judge off` turns it off.
- **`eva run` in a script** has nobody to ask: steps needing a yes are refused (exit code 5). On a new install without a judge it also refuses inline code and files the agent just wrote (`--ask smart` lets them run).
- **What leaves the computer:** a hosted model gets your words and read files; a hosted judge gets what is above. Web search uses a free service (`eva settings set web.search off` turns it off).
- **`/undo`** covers files up to 5 MB each, not what a command did elsewhere.

**Full access** is for a container or a spare computer:

```sh
eva --yolo
```

`/mode full` does the same in a conversation. Eva then runs every command, changes and deletes files anywhere on the computer and uses the network, and asks nothing. A page or a file that she reads can mislead her. The first time she shows this warning and wants a yes. She still refuses to wipe a disk or your home folder and to change her own safety settings, but she only reads the command: a script can hide it from her. `/ask` ends it.

`eva run --yolo "…"` does the same without a screen, once you said yes on that computer. Where nobody sits at the computer, `EVA_FULL_ACCESS=understood eva run --yolo "…"` says yes for that one run. An agent that Eva started cannot turn full access on through `eva`, and what a script writes into `settings.toml` does not count. That is a seat belt and no wall: a program made to deceive Eva runs with your rights. To start `eva` this way every time, type `/mode full here` for this folder or `/mode full always` for every folder. `/mode full never` ends that for every folder and for the one you are in. Say it in each folder where you chose `here`.

## All commands

In a conversation, `/` opens the list and `/help` explains it.

In iTerm2, Kitty, WezTerm or Ghostty you can start with `EVA_INLINE_IMAGES=1 eva` in a trusted folder. This lets a reply show local PNGs and charts. Use `/show preview.png` to see a project image without calling a model. Links to remote images stay links. Use Ctrl+V to paste an image directly if your terminal intercepts Command+V.

<!-- commands -->

| Conversation | |
| --- | --- |
| `/new` | A new conversation. The old one stays |
| `/resume` | Go on with an earlier conversation |
| `/scrollback` | Print this chat’s messages in the terminal |
| `/rename` | Give this conversation another name |
| `/fork` | Go on in a copy. This one stays as it is |
| `/rewind` | Go back to an earlier message of yours |
| `/undo` | Put back the files Eva changed last |
| `/redo` | Take the last /undo back |
| `/retry` | Ask your last message once more |
| `/compact` | Make the conversation shorter now |
| `/context` | What fills the conversation |
| `/btw` | A question beside the work. It is not kept |
| `/export` | Write the conversation into a file here |
| `/copy` | Copy the last answer. Also /copy code and /copy diff |
| `/find` | Find words in earlier chats |

| While Eva works | |
| --- | --- |
| `/stop` | Stop what Eva does now |
| `/steer` | Guide the next step with a message |
| `/queue` | The messages that wait |
| `/helpers` | The helpers of this conversation |

| Model and numbers | |
| --- | --- |
| `/model` | Choose the model |
| `/login` | Sign in to a plan or a service, or see what is ready |
| `/logout` | Sign out, or take a key away |
| `/effort` | Choose how long the model thinks |
| `/usage` | Plans, tokens and worth, here and in the last days |
| `/status` | What this conversation uses |

| Safety | |
| --- | --- |
| `/mode` | What Eva asks before she does it |
| `/yolo` | Full access: Eva asks nothing |
| `/level` | How much Eva may do on this computer |
| `/plan` | Eva only writes a plan. You say when she does it |
| `/add-dir` | Open another folder for this conversation |
| `/cd` | Go to another folder. A new chat begins there |
| `/ask` | End full access and what you allowed |
| `/allowed` | What ran without a question |

| Files | |
| --- | --- |
| `/diff` | What changed in the project |
| `/review` | A careful look at the changes |
| `/init` | Write or improve AGENTS.md of the project |
| `/file` | Send a file along: /file and its path |
| `/show` | Show a project PNG in this terminal |

| What Eva knows and has | |
| --- | --- |
| `/skills` | The skills. Enter puts one into the line |
| `/plugins` | What Eva can use here, and what is missing |
| `/reload` | Read the folder's rules and skills again |
| `/hooks` | Programs of yours that Eva runs while she works |
| `/goal` | Work on until a goal is reached |

| Look and help | |
| --- | --- |
| `/help` | The commands |
| `/theme` | Choose the colours |
| `/settings` | Everything you can change, with its value now |
| `/keys` | All keys |
| `/doctor` | What is wrong, and what helps |
| `/about` | Eva's version, the model and the folder |
| `/quit` | Leave |

<!-- commands -->

On the command line:

| Command | Does |
| --- | --- |
| `eva "TASK"`, `eva -c`, `eva -r` | Starts with a task, goes on with the last chat here, or lists the earlier ones |
| `eva run "TASK"` | Does one task without a screen. `--check "cargo test"` lets Eva work on until that command passes |
| `eva lanes` | Your models: add, switch on and off, remove |
| `eva mcp add`, `eva plugins` | Tool servers and apps |
| `eva batteries` | What Eva can use here: browser, web search, documents, pictures, video and more. `eva batteries install all` gets what needs no sign-in |
| `eva history`, `eva import` | Sessions of other agents on this computer, and chats from ChatGPT or Claude exports |
| `eva settings`, `eva level`, `eva judge`, `eva doctor` | Settings, how much Eva may do, who looks at risky steps, and what is wrong |
| `eva trust` | Whether programs that a folder names in its Git settings may run. Eva starts no hooks or tool servers of a folder |
| `eva update`, `eva forget` | How to update, and delete the whole data folder of Eva with the keys she saved |

`eva --help` and `eva COMMAND --help` say more.

**Google Cloud with the sign-in of `gcloud`** instead of a key: `eva run --provider vertex --project PROJECT --model MODEL "…"`. To keep it, set `model.provider`, `vertex.project` and `vertex.model` with `eva settings set`.

## How she compares

On 56 public tasks that nobody of us had looked at, two tries each, with the same model for all: Eva of 23 December 95 of 112, Goose 1.64.0 93, a newer trial build of Eva 90. That shows no difference, and no released version has run this test. [MEASURED.md](MEASURED.md) says how it was measured, and has our own tasks with Pi and OMP.

## What the install script does

It compares the SHA-256 checksum of the download, needs no administrator and starts no service. On Windows it adds its folder to your own PATH; on macOS and Linux it says when `~/.local/bin` is not in it. It stops when it finds another program named `eva`. `EVA_VERSION=0.31.0` before `sh` takes that version and not the newest. You can read [install.sh](install.sh) and [install.ps1](install.ps1) first, or take the archive from the [releases](https://github.com/@REPOSITORY@/releases) yourself. The programs are not signed yet: when you download one in a browser, Windows and macOS warn you.

The program is one file. See the [latest release](https://github.com/@REPOSITORY@/releases/latest) for the download size on each system.

## The whole Eva

This is the agent of the [Eva workspace](https://github.com/jamesarslan/eva-agent-workspace), alone. The workspace has it too, and adds a page in your browser, work on several computers, routines, a memory and the agents of other makers. Do not install both: the workspace brings its own `eva`.

## Build it

```sh
cargo build --release --locked -p eva-cli    # target/release/eva
```

You need Rust and a C compiler. This repository is made by a command from the workspace, where the changes happen. [CONTRIBUTING.md](CONTRIBUTING.md) says how to send one.

## Licence

Eva is open source under the [MIT license](LICENSE). Keep the copyright and permission notice with copies or substantial portions of the software. The programs of others that are built in keep their own licences, listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

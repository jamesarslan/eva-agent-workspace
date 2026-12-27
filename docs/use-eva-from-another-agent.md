# Use Eva from another agent

Claude Code, Codex, Antigravity and others can set Eva up, hand her a task and read what came of it. They start `eva run`, which needs no window and no running service.

## Let your agent set it up

Paste this into your agent. You can paste it again later: what is there already stays.

```text
Set up Eva on this computer, so that you can hand coding work to her.
Never ask me for a key or a password here, and never read one from a file.
Do not change how much Eva may do: no `eva level NAME`, no `--yolo`, no `--allow`.
If your commands run in a sandbox (Codex and Antigravity have one), run every `eva` command outside
of it from the start: Eva needs the network and her own folder. Ask me if you need a yes for that.
If a step fails, stop and show me the message.

1. Run `eva --version`. If it answers, keep that Eva and go on with step 3.
2. Ask me which one I want:
   a) Only the agent for the terminal. macOS and Linux:
      curl -fsSL https://raw.githubusercontent.com/jamesarslan/eva-agent-cli/main/install.sh | sh
      Windows (PowerShell):
      irm https://raw.githubusercontent.com/jamesarslan/eva-agent-cli/main/install.ps1 | iex
   b) The whole Eva, with a page in the browser: follow "In the terminal: a release bundle" in
      https://github.com/jamesarslan/eva-agent-workspace/blob/main/docs/getting-started.md
      and compare the file with SHA256SUMS. `eva setup` lets Eva start with the computer: ask me first.
   If `eva` is not found afterwards, tell me the line for my PATH that the install printed, and go
   on with the full path of the program.
3. Run `eva doctor` and tell me what it marks as failed.
4. Look for a model: eva run --json "Answer with one word: ready"
   Exit code 0: tell me the model, and from standard error whether it runs at home or at a service.
   Otherwise show me `error`, and let me do ONE of these in a terminal of my own, then try again:
   - My own model server: start it. Eva finds llama.cpp, vLLM, LM Studio and Ollama.
   - A key: eva lanes add gemini --service vertex --key-from-vault
     Eva asks me for the key there. anthropic, openai and openrouter work the same way.
   - A ChatGPT plan: install Codex, run `codex login`, then add --account chatgpt to each eva run.
5. One small real task: in a new temporary folder write a function with a mistake and a test that
   fails because of it. Then run there, with the command of that test:
   eva run --json --check "TEST COMMAND" "Fix the bug that makes the test fail. Leave the test unchanged."
   It worked when the exit code is 0 and `refused` is empty. Run the test yourself too.
   If every step was refused, Eva stands at Safe: ask me whether I want to type `eva level balanced`.
6. Run `eva level` and tell me how much Eva may do now. Then tell me the version, the model, what the
   task did, and what is left for me.
```

**Take it back.** The agent alone: `sh ~/.local/share/eva-agent/uninstall.sh`, with `--all` also chats and keys. [On Windows](https://github.com/jamesarslan/eva-agent-cli#remove-it) there is a script too. The whole Eva: [Remove her](maintenance.md#windows-installer-and-linux-packages).

## Teach your agent to hand work over

Put this into `AGENTS.md`, `CLAUDE.md` or a skill:

```markdown
## Hand work to Eva

Eva is another coding agent on this computer. When I ask for her, or for a second pair of hands:

- `eva run --json --workspace /path/of/the/project --check "npm test" "TASK"`, with the command that
  proves the work. She works in that folder, whatever folder your shell is in. She knows nothing of
  our chat, so name the files and the rules in TASK.
- Start her outside your sandbox at once: she needs the network and her own folder.
- It can take many minutes. Use your own way to run a command in the background, or a time limit of
  at least ten minutes. Add no `&`, `nohup`, pipe or redirection: my rule allows only `eva run`.
- Standard output is one JSON: `answer`, `checks`, `refused`, `session_id`, `error`. Exit code 0:
  done, the check passed. 6: the check still fails. 4: a limit. 3: I must see to the key or sign-in.
  Another code: `error` says why.
- Go on in the same chat: `eva run --json --session ID "…"`. When a run was stopped: the first line
  again, with `--continue "Go on"` in place of the task.
- Read `refused` after every code, not only after 5. Tell me what was not allowed. Never add
  `--yolo` or `--allow`, never change `eva level`: I decide. Look at the changes before you say done.
```

`eva run --help` has all codes and fields.

## Let your agent start her

Most agents ask you before each command. To let one start `eva run` by itself, allow just that. **It is more than it looks:** Eva then works with your rights, outside the agent’s closed room, and runs what stands after `--check` without a question.

Allow `eva run`, not all of `eva`. An agent that you started is no agent of Eva’s: for her it counts as you, so another command such as `eva level balanced` would change her.

A rule compares the words that the agent types. When `eva` is not on your `PATH`, put the full path into the rule too, for example `Bash(/home/user/.local/bin/eva run *)`.

| Program | One run without a window | A rule that stays |
| --- | --- | --- |
| Claude Code | `claude -p "TASK" --allowedTools "Bash(eva run *)"` | `.claude/settings.json`: `{"permissions": {"allow": ["Bash(eva run *)"]}}` |
| Codex | `codex exec -s workspace-write -c sandbox_workspace_write.network_access=true --add-dir ~/.eva-runtime/work-native "TASK"` | `~/.codex/rules/eva.rules`: `prefix_rule(pattern=["eva", "run"], decision="allow")` |
| Antigravity | `agy -p "TASK" --settings '{"permissions": {"allow": ["command(eva run)"]}}'` | `~/.gemini/antigravity-cli/settings.json`, the same text |
| OMP | `omp -p "TASK"` | `.omp/config.yml`, under `bash:` and `patterns:`: `- {match: "eva run*", approval: allow}` |
| OpenCode 1 | `opencode run "TASK"` | `opencode.json`: `"permission": {"bash": {"*": "ask", "eva run *": "allow"}}` |
| Goose | `goose run -t "TASK"` | asks nothing unless you changed its mode |
| Gemini CLI | `gemini -p "TASK"` with the rule | `~/.gemini/policies/eva.toml`, see below |
| Grok Build, where Cursor’s documentation leads now | `grok -p "TASK"` with the rule | `~/.grok/config.toml`, see below |

For Gemini CLI, in `eva.toml`:

```toml
[[rule]]
toolName = "run_shell_command"
commandPrefix = "eva run"
decision = "allow"
priority = 100
```

For Grok Build, in `config.toml`:

```toml
[permission]
rules = [{ action = "allow", tool = "bash", pattern = "eva run *" }]
```

The lines for one run of the first six were tried on a Mac with Eva 0.27.0 in December 2026, and so were the rules of Codex, OMP and OpenCode. Gemini CLI and Grok Build stand here as their documentation says, not tried. For the older `cursor-agent` we found no documentation any more.

**Closed rooms.** Codex and Antigravity run commands without a network, so Eva reaches no model, not even one at home. She says so, with exit code 1. The Codex line for one run opens the network for all its commands, and the folder where Eva keeps her chats. The rules of Codex and Antigravity let only `eva run` out of the room. `eva doctor` says when it runs in such a room.

**When your agent ends.** Eva stops with it: when the agent tells her to, and on macOS and Linux also when nobody can read her answer any more. The commands that she started end too.

## Eva’s tools in your agent

The tool server (MCP) is for something else: web search, web pages, and with a [running Eva](setup-and-service.md) also her memory, projects, runs and [the apps you share](plugins.md). For a coding task, `eva run` is simpler. `--read-only` takes away what changes something.

Without `--read-only`, `eva_runs_start` starts a run of the workbench: another coding agent works in a copy of the repository. It is the agent that Eva uses for runs, or the one named as `profile`. The answer has the `run_id`. `eva_runs_show` tells what became of it, with the branch and what the check found, and waits up to 50 seconds for that. A plan waits for a yes with `eva_runs_reply`.

| Program | Add it |
| --- | --- |
| Claude Code | `claude mcp add eva -- eva mcp serve --read-only` |
| Codex | `codex mcp add eva -- eva mcp serve --read-only` |
| Antigravity | `agy mcp add eva -- eva mcp serve --read-only` |
| Goose | `goose session --with-extension "eva mcp serve --read-only"` |
| OpenCode 1 | `opencode.json`: `"mcp": {"eva": {"type": "local", "command": ["eva", "mcp", "serve", "--read-only"]}}` |
| OMP, Gemini CLI, Cursor | the text below in `.omp/mcp.json`, `.gemini/settings.json` or `.cursor/mcp.json` |

```json
{"mcpServers": {"eva": {"command": "eva", "args": ["mcp", "serve", "--read-only"]}}}
```

Eva’s tools were tried in Claude Code, Codex, OMP, Goose and OpenCode, and in Antigravity as a plugin of one project. Gemini CLI and Cursor stand here as their documentation says, not tried.

## The other way round

Eva can start Claude Code and Codex herself, in [Work](work.md): each with its own program and sign-in, and she shows their steps and questions. Antigravity works for her in [Chat and in runs](who-does-the-work.md), not in Work. See [which sign-in works where](agent-sign-ins.md) and [who does the work](who-does-the-work.md).
